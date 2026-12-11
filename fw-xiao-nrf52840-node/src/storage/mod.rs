//! USB drive on the external QSPI flash, with a fixed-size log file
//!
//! See the README ("USB drive and log") for how it is used.

pub mod flash_disk;
pub mod layout;
pub mod logger;
pub mod usb_msc;
