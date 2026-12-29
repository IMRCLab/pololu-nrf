//! VL53L8CX time-of-flight sensor on SPI.

use embassy_nrf::gpio::{Level, Output, OutputDrive, Pin};
use embassy_nrf::spim::{self, Error, Frequency, MODE_3, Spim};
use embassy_nrf::{Peri, bind_interrupts, peripherals};
use vl53_8x8::bus::VlBusAsync;

bind_interrupts!(struct Irqs {
    SPI2 => spim::InterruptHandler<peripherals::SPI2>;
});

/// Zones per row and column
pub const SIDE: usize = 4;

/// Distances in mm, row by row. `None` = no valid distance
pub type Grid = [Option<i16>; SIDE * SIDE];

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

    async fn write_selected(&mut self, reg: u16, data: &[u8]) -> Result<(), Error> {
        self.spi.write(&(reg | 0x8000).to_be_bytes()).await?;
        for chunk in data.chunks(MAX_WRITE) {
            self.spi.write(chunk).await?;
        }
        Ok(())
    }

    async fn read_selected(&mut self, reg: u16, data: &mut [u8]) -> Result<(), Error> {
        self.spi.write(&(reg & 0x7FFF).to_be_bytes()).await?;
        self.spi.read(data).await
    }
}

/// Lets the `vl53-8x8` driver use our SPI. The address is only for I2C
impl VlBusAsync for TofSpi {
    type Error = Error;

    async fn write(&mut self, _addr: u8, reg: u16, data: &[u8]) -> Result<(), Error> {
        self.cs.set_low();
        let result = self.write_selected(reg, data).await;
        self.cs.set_high();
        result
    }

    async fn read(&mut self, _addr: u8, reg: u16, data: &mut [u8]) -> Result<(), Error> {
        self.cs.set_low();
        let result = self.read_selected(reg, data).await;
        self.cs.set_high();
        result
    }
}
