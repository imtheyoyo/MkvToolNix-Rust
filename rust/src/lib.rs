//! Bibliothèque publique de mkvtoolnix-rs.
//! Expose la logique de merge/split pour réutilisation par la GUI.

pub mod common;
pub mod extract;
pub mod info;
pub mod merge;
pub mod propedit;

// Réexporter les types utiles pour la GUI.
pub use merge::MergeArgs;