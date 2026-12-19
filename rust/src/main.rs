//! Point d'entrée unique : dispatche vers mkvmerge / mkvinfo / mkvextract
//! selon le premier argument, à l'identique de l'original.

mod common;
mod extract;
mod info;
mod merge;

use clap::Parser;

#[derive(Parser)]
#[command(name = "mkvtoolnix-rs", version, about = "Copie personnelle de MKVToolNix (usage personnel)")]
enum Cli {
    /// Créer un fichier Matroska à partir d'autres fichiers (mkvmerge).
    Merge(merge::MergeArgs),
    /// Obtenir des informations sur un fichier Matroska (mkvinfo).
    Info(info::InfoArgs),
    /// Extraire des pistes d'un fichier Matroska (mkvextract).
    Extract(extract::ExtractArgs),
}

fn main() -> anyhow::Result<()> {
    match Cli::parse() {
        Cli::Merge(args) => merge::run(args),
        Cli::Info(args) => info::run(args),
        Cli::Extract(args) => extract::run(args),
    }
}