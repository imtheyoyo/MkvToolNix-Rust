//! Fondations communes : EBML, Matroska.
//! Ce module est le pendant Rust de `src/common/` du C++ original.

pub mod ebml;
pub mod aac;
pub mod matroska;
pub mod ids;
pub mod util;
pub mod mkv_writer;
pub mod pure_streams;
pub mod ogg_muxer;