//! On-disk storage for the identity and the trust store.

pub mod error;
pub mod identity_file;
pub mod paths;
pub mod secure;

pub use error::{Result, StoreError};
pub use identity_file::load_or_create;
pub use paths::{data_dir, identity_path, trust_store_path};
pub use secure::{ensure_dir, exists, read_secret, write_secret};
