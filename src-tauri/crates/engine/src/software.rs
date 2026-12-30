//! Windows manager updates are separate from the component library. Only a
//! release from the built-in repository can supply a candidate. A download
//! never authorizes opening it or replacing the installed desktop.
mod release;
mod staging;
pub use release::{Catalog, Edition, Release, lookup};
pub use staging::Folders;

#[cfg(test)]
mod tests;
