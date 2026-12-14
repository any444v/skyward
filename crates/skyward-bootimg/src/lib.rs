//! Android boot images with header version 3 or 4, and of older phones
//! with version 0 to 2, and the newc archives
//! their ramdisks are: read, changed and written again, by the image packer
//! on a computer and by the recovery on the phone.

mod image;
mod legacy;
mod ramdisk;

pub use image::BootImage;
pub use legacy::LegacyImage;
pub use ramdisk::{lz4_legacy, Compression, Entry, Ramdisk};
