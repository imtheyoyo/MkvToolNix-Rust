//! Backend Matroska embarqué dans le GUI (copie autonome des modules
//! `common/` + `merge/` du crate parent, pour que le GUI reste isolé
//! et que la CI Windows ne hérite pas des features plateforme du parent).

pub mod aac;
pub mod ebml;
pub mod ids;
pub mod matroska;
pub mod merge;
pub mod mkv_writer;
pub mod ogg_muxer;
pub mod pure_streams;
pub mod util;