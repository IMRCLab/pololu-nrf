//! Board IMU: LSM6DSO accelerometer/gyroscope and LIS3MDL magnetometer.

use core::f32::consts::PI;

use embassy_rp::{
    i2c::{Async, I2c as RpI2c},
    peripherals::I2C0,
};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, mutex::Mutex};
use embassy_time::{Duration, Instant, Ticker, Timer};
use embedded_hal_async::i2c::I2c;
use libm::{atan2f, cosf, sinf, sqrtf};

const LSM6DSO_ADDRESS: u8 = 0x6B;
const LIS3MDL_ADDRESS: u8 = 0x1E;

const WHO_AM_I_REGISTER: u8 = 0x0F;
const LSM6DSO_ID: u8 = 0x6C;
const LIS3MDL_ID: u8 = 0x3D;

const LSM6DSO_CTRL1_XL: u8 = 0x10;
const LSM6DSO_CTRL2_G: u8 = 0x11;
const LSM6DSO_CTRL3_C: u8 = 0x12;
const LSM6DSO_OUTX_L_G: u8 = 0x22;

const LIS3MDL_CTRL_REG1: u8 = 0x20;
const LIS3MDL_CTRL_REG2: u8 = 0x21;
const LIS3MDL_CTRL_REG3: u8 = 0x22;
const LIS3MDL_CTRL_REG4: u8 = 0x23;
const LIS3MDL_OUT_X_L: u8 = 0x28;
const LIS3MDL_AUTO_INCREMENT: u8 = 0x80;

/// Latest successfully acquired IMU sample.
static LATEST_IMU_SAMPLE: Mutex<CriticalSectionRawMutex, Option<ImuSample>> = Mutex::new(None);
static LATEST_ATTITUDE: Mutex<CriticalSectionRawMutex, Option<Attitude>> = Mutex::new(None);

/// One complete sample from the board IMU.
///
/// Units:
/// - acceleration: g
/// - angular velocity: degrees per second
/// - magnetic field: gauss
#[derive(Clone, Copy, Debug)]
pub struct ImuSample {
    pub acceleration_g: [f32; 3],
    pub angular_velocity_dps: [f32; 3],
    pub magnetic_field_gauss: [f32; 3],
    pub timestamp: Instant,
}

/// Roll, pitch and yaw in degrees, using the IMU sample timestamp.
#[derive(Clone, Copy, Debug)]
pub struct Attitude {
    pub roll_deg: f32,
    pub pitch_deg: f32,
    pub yaw_deg: f32,
    pub timestamp: Instant,
}

#[derive(Debug)]
pub enum Error<E> {
    I2c(E),
    UnexpectedLsm6dso,
    UnexpectedLis3mdl,
}

pub struct Imu<I2C> {
    i2c: I2C,
}

impl<I2C> Imu<I2C> {
    pub fn new(i2c: I2C) -> Self {
        Self { i2c }
    }

    // pub fn into_inner(self) -> I2C {
    //     self.i2c
    // }
}

impl<I2C> Imu<I2C>
where
    I2C: I2c,
{
    async fn read_register(&mut self, address: u8, register: u8) -> Result<u8, Error<I2C::Error>> {
        let mut value = [0u8];

        self.i2c
            .write_read(address, &[register], &mut value)
            .await
            .map_err(Error::I2c)?;

        Ok(value[0])
    }

    async fn write_register(
        &mut self,
        address: u8,
        register: u8,
        value: u8,
    ) -> Result<(), Error<I2C::Error>> {
        self.i2c
            .write(address, &[register, value])
            .await
            .map_err(Error::I2c)
    }

    pub async fn init(&mut self) -> Result<(), Error<I2C::Error>> {
        let lsm6dso_id = self
            .read_register(LSM6DSO_ADDRESS, WHO_AM_I_REGISTER)
            .await?;
        if lsm6dso_id != LSM6DSO_ID {
            return Err(Error::UnexpectedLsm6dso);
        }

        let lis3mdl_id = self
            .read_register(LIS3MDL_ADDRESS, WHO_AM_I_REGISTER)
            .await?;
        if lis3mdl_id != LIS3MDL_ID {
            return Err(Error::UnexpectedLis3mdl);
        }

        // The RP2040 can reset while the sensors remain powered (for example,
        // while entering the USB bootloader). Reset both sensors so warm and
        // cold starts always begin from the same register state.
        self.write_register(LSM6DSO_ADDRESS, LSM6DSO_CTRL3_C, 0x01)
            .await?;
        loop {
            let ctrl3 = self.read_register(LSM6DSO_ADDRESS, LSM6DSO_CTRL3_C).await?;
            if ctrl3 & 0x01 == 0 {
                break;
            }
            Timer::after(Duration::from_millis(1)).await;
        }

        self.write_register(LIS3MDL_ADDRESS, LIS3MDL_CTRL_REG2, 0x04)
            .await?;
        Timer::after(Duration::from_millis(10)).await;

        self.write_register(LSM6DSO_ADDRESS, LSM6DSO_CTRL3_C, 0x44)
            .await?;
        self.write_register(LSM6DSO_ADDRESS, LSM6DSO_CTRL1_XL, 0x40)
            .await?;
        self.write_register(LSM6DSO_ADDRESS, LSM6DSO_CTRL2_G, 0x4C)
            .await?;

        // Temperature enabled, ultra-high-performance X/Y, 80 Hz.
        self.write_register(LIS3MDL_ADDRESS, LIS3MDL_CTRL_REG1, 0xF0)
            .await?;
        self.write_register(LIS3MDL_ADDRESS, LIS3MDL_CTRL_REG2, 0x00)
            .await?;
        self.write_register(LIS3MDL_ADDRESS, LIS3MDL_CTRL_REG3, 0x00)
            .await?;
        // Ultra-high-performance Z.
        self.write_register(LIS3MDL_ADDRESS, LIS3MDL_CTRL_REG4, 0x0C)
            .await?;

        Ok(())
    }

    async fn read_accel_gyro(&mut self) -> Result<([f32; 3], [f32; 3]), Error<I2C::Error>> {
        let mut data = [0u8; 12];

        self.i2c
            .write_read(LSM6DSO_ADDRESS, &[LSM6DSO_OUTX_L_G], &mut data)
            .await
            .map_err(Error::I2c)?;

        let raw_gyro = decode_reg_vector(&data[0..6]);
        let raw_acceleration = decode_reg_vector(&data[6..12]);

        // ±2 g sensitivity: 0.061 mg/LSB.
        let acceleration_g = raw_acceleration.map(|value| value as f32 * 0.061 / 1000.0);

        // ±2000 dps sensitivity: 70 mdps/LSB.
        let angular_velocity_dps = raw_gyro.map(|value| value as f32 * 70.0 / 1000.0);

        Ok((acceleration_g, angular_velocity_dps))
    }

    async fn read_magnetic_field(&mut self) -> Result<[f32; 3], Error<I2C::Error>> {
        let mut data = [0u8; 6];

        self.i2c
            .write_read(
                LIS3MDL_ADDRESS,
                &[LIS3MDL_OUT_X_L | LIS3MDL_AUTO_INCREMENT],
                &mut data,
            )
            .await
            .map_err(Error::I2c)?;

        let raw = decode_reg_vector(&data);

        // ±4 gauss sensitivity: 6842 LSB/gauss.
        Ok(raw.map(|value| value as f32 / 6842.0))
    }

    pub async fn read(&mut self) -> Result<ImuSample, Error<I2C::Error>> {
        let (acceleration_g, angular_velocity_dps) = self.read_accel_gyro().await?;

        let magnetic_field_gauss = self.read_magnetic_field().await?;

        Ok(ImuSample {
            acceleration_g,
            angular_velocity_dps,
            magnetic_field_gauss,
            timestamp: Instant::now(),
        })
    }
}

fn decode_reg_vector(data: &[u8]) -> [i16; 3] {
    [
        i16::from_le_bytes([data[0], data[1]]),
        i16::from_le_bytes([data[2], data[3]]),
        i16::from_le_bytes([data[4], data[5]]),
    ]
}

/// Returns a copy of the latest successful IMU sample.
pub async fn latest() -> Option<ImuSample> {
    *LATEST_IMU_SAMPLE.lock().await
}

/// Returns a copy of the latest roll, pitch and yaw estimate.
pub async fn latest_attitude() -> Option<Attitude> {
    *LATEST_ATTITUDE.lock().await
}

/// Samples the board IMU at 100 Hz.
///
/// This task exclusively owns I2C0 for its entire lifetime.
#[embassy_executor::task]
pub async fn imu_task(i2c: RpI2c<'static, I2C0, Async>) {
    let mut imu = Imu::new(i2c);

    // Keep retrying initialization in case the sensor is temporarily
    // unavailable during startup.
    loop {
        if imu.init().await.is_ok() {
            break;
        }

        Timer::after(Duration::from_secs(1)).await;
    }

    let mut ticker = Ticker::every(Duration::from_millis(10));

    loop {
        ticker.next().await;

        if let Ok(sample) = imu.read().await {
            *LATEST_IMU_SAMPLE.lock().await = Some(sample);
        }
    }
}

/// Computes roll, pitch and yaw from the latest IMU samples.
#[embassy_executor::task]
pub async fn attitude_task() {
    let mut filter = ComplementaryFilter::new(0.9);
    let mut ticker = Ticker::every(Duration::from_millis(5));

    loop {
        ticker.next().await;

        let Some(sample) = latest().await else {
            continue;
        };

        if let Some(attitude) = filter.update(sample) {
            *LATEST_ATTITUDE.lock().await = Some(attitude);
        }
    }
}

struct ComplementaryFilter {
    roll: f32,
    pitch: f32,
    yaw: f32,
    alpha: f32,
    previous_timestamp: Option<Instant>,
}

impl ComplementaryFilter {
    const fn new(alpha: f32) -> Self {
        Self {
            roll: 0.0,
            pitch: 0.0,
            yaw: 0.0,
            alpha,
            previous_timestamp: None,
        }
    }

    fn update(&mut self, sample: ImuSample) -> Option<Attitude> {
        if self.previous_timestamp == Some(sample.timestamp) {
            return None;
        }

        let [ax, ay, az] = sample.acceleration_g;
        let acc_roll = atan2f(ay, sqrtf(ax * ax + az * az));
        let acc_pitch = atan2f(-ax, sqrtf(ay * ay + az * az));
        let mag_yaw = magnetic_yaw(sample.magnetic_field_gauss, acc_roll, acc_pitch);

        if let Some(previous) = self.previous_timestamp {
            let dt = (sample.timestamp.duration_since(previous).as_micros() as f32 / 1_000_000.0)
                .clamp(0.000_1, 0.1);
            let [gx, gy, gz] = sample.angular_velocity_dps.map(f32::to_radians);

            let predicted_roll = self.roll + gx * dt;
            let predicted_pitch = self.pitch + gy * dt;
            let predicted_yaw = wrap_pi(self.yaw + gz * dt);

            self.roll = self.alpha * predicted_roll + (1.0 - self.alpha) * acc_roll;
            self.pitch = self.alpha * predicted_pitch + (1.0 - self.alpha) * acc_pitch;
            self.yaw =
                wrap_pi(predicted_yaw + (1.0 - self.alpha) * wrap_pi(mag_yaw - predicted_yaw));
        } else {
            self.roll = acc_roll;
            self.pitch = acc_pitch;
            self.yaw = mag_yaw;
        }

        self.previous_timestamp = Some(sample.timestamp);

        Some(Attitude {
            roll_deg: self.roll.to_degrees(),
            pitch_deg: self.pitch.to_degrees(),
            yaw_deg: self.yaw.to_degrees(),
            timestamp: sample.timestamp,
        })
    }
}

fn magnetic_yaw(magnetic_field: [f32; 3], roll: f32, pitch: f32) -> f32 {
    let [mx, my, mz] = magnetic_field;
    let horizontal_x = mx * cosf(pitch) + mz * sinf(pitch);
    let horizontal_y =
        mx * sinf(roll) * sinf(pitch) + my * cosf(roll) - mz * sinf(roll) * cosf(pitch);

    wrap_pi(atan2f(-horizontal_y, horizontal_x))
}

fn wrap_pi(mut angle: f32) -> f32 {
    while angle > PI {
        angle -= 2.0 * PI;
    }
    while angle < -PI {
        angle += 2.0 * PI;
    }
    angle
}
