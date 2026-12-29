//! VL53L8CX time-of-flight sensor on SPI.

use core::convert::Infallible;

use embassy_nrf::gpio::{Level, Output, OutputDrive, Pin};
use embassy_nrf::spim::{self, Frequency, MODE_3, Spim};
use embassy_nrf::{Peri, bind_interrupts, peripherals};
use embassy_time::{Delay, Timer};
use vl53_8x8::bus::VlBusAsync;
use vl53_8x8::{Error, Resolution, Sensor};

use crate::usb;

bind_interrupts!(struct Irqs {
    SPI2 => spim::InterruptHandler<peripherals::SPI2>;
});

/// Zones per row and column
pub const SIDE: usize = 8;

/// Distances in mm, row by row. `None` = no valid distance
pub type Grid = [Option<i16>; SIDE * SIDE];

/// Anything closer than this turns the LED blue
const CLOSE_MM: i16 = 200;

/// embassy-nrf copies data from flash through a RAM buffer of this size and panics if the
/// data is longer (the SPI DMA can't read flash)
const MAX_WRITE: usize = 512;

/// Register access to the sensor: a 16-bit address (top bit set = write), then the data,
/// all while CS is low
pub struct TofSpi {
    spi: Spim<'static>,
    cs: Output<'static>,
}

impl TofSpi {
    pub fn new(
        spi: Peri<'static, peripherals::SPI2>,
        sck: Peri<'static, impl Pin>,
        miso: Peri<'static, impl Pin>,
        mosi: Peri<'static, impl Pin>,
        cs: Peri<'static, impl Pin>,
    ) -> Self {
        let mut config = spim::Config::default();
        config.frequency = Frequency::M2; // the sensor allows up to 3 MHz
        config.mode = MODE_3;
        Self {
            spi: Spim::new(spi, Irqs, sck, miso, mosi, config),
            cs: Output::new(cs, Level::High, OutputDrive::Standard),
        }
    }

    async fn write_selected(&mut self, reg: u16, data: &[u8]) -> Result<(), spim::Error> {
        self.spi.write(&(reg | 0x8000).to_be_bytes()).await?;
        for chunk in data.chunks(MAX_WRITE) {
            self.spi.write(chunk).await?;
        }
        Ok(())
    }

    async fn read_selected(&mut self, reg: u16, data: &mut [u8]) -> Result<(), spim::Error> {
        self.spi.write(&(reg & 0x7FFF).to_be_bytes()).await?;
        self.spi.read(data).await
    }
}

/// Lets the `vl53-8x8` driver use our SPI. The address is only for I2C
impl VlBusAsync for TofSpi {
    type Error = spim::Error;

    async fn write(&mut self, _addr: u8, reg: u16, data: &[u8]) -> Result<(), spim::Error> {
        self.cs.set_low();
        let result = self.write_selected(reg, data).await;
        self.cs.set_high();
        result
    }

    async fn read(&mut self, _addr: u8, reg: u16, data: &mut [u8]) -> Result<(), spim::Error> {
        self.cs.set_low();
        let result = self.read_selected(reg, data).await;
        self.cs.set_high();
        result
    }
}

/// Measures forever. After an error (red: no sensor found, red + green: another one) it
/// starts again with uploading the sensor's firmware.
#[embassy_executor::task]
pub async fn task(
    spi: TofSpi,
    mut red: Output<'static>,
    mut green: Output<'static>,
    mut blue: Output<'static>,
) {
    let mut sensor = Sensor::new(spi, Delay);
    loop {
        let Err(error) = measure(&mut sensor, &mut green, &mut blue).await;
        blue.set_high();
        red.set_low();
        green.set_level(matches!(error, Error::NotAlive).into());
        Timer::after_millis(500).await;
        red.set_high();
        green.set_high();
    }
}

/// Uploads the sensor's firmware, then measures and prints the distances until an error occurs.
/// Blue: something is closer than `CLOSE_MM`, green: nothing is
async fn measure(
    sensor: &mut Sensor<TofSpi, Delay>,
    green: &mut Output<'static>,
    blue: &mut Output<'static>,
) -> Result<Infallible, Error<spim::Error>> {
    sensor.init().await?;
    sensor.set_resolution(Resolution::Res8x8).await?;
    sensor.set_ranging_frequency_hz(15).await?; // the maximum for 8x8
    sensor.start_ranging().await?;
    loop {
        sensor.poll_data_ready().await?;
        let data = sensor.get_ranging_data().await?;
        // Status 5 and 9: the distance is valid
        let grid: Grid = core::array::from_fn(|i| {
            matches!(data.target_status[i], 5 | 9).then_some(data.distance_mm[i])
        });
        usb::GRID.signal(grid);

        let close = grid.iter().flatten().any(|&mm| mm < CLOSE_MM);
        blue.set_level((!close).into());
        green.set_level(close.into());
    }
}
