//! mkvinfo — pendant de `src/info/` : affichage d'information sur un Matroska.

use anyhow::Result;
use clap::Parser;
use std::path::PathBuf;

use crate::common::ids::{TRACKTYPE_AUDIO, TRACKTYPE_VIDEO};

#[derive(Parser, Debug)]
pub struct InfoArgs {
    /// Fichier Matroska à analyser.
    pub file: PathBuf,

    /// Options avancées (placeholder).
    #[arg(short = 'q', long = "quiet")]
    pub quiet: bool,
}

pub fn run(args: InfoArgs) -> Result<()> {
    // Mode debug : lister les IDs EBML de premier niveau
    if std::env::var("MKVTOOLNIX_DEBUG_EBML").is_ok() {
        return list_ebml_ids(&args.file);
    }
    
    let (info, tracks) = crate::common::matroska::read_tracks(&args.file)?;
    if args.quiet {
        return Ok(());
    }
    // La durée Matroska (Element Duration) est en unités de TimecodeScale ;
    // on convertit en nanosecondes pour l'affichage (comme mkvinfo).
    let duration_ns = info.duration.saturating_mul(info.timecode_scale.max(1));
    println!("Fichier : {}", args.file.display());
    println!("  Muxing app : {}", info.muxing_app);
    println!("  Writing app : {}", info.writing_app);
    println!("  Durée : {} ns", duration_ns);
    println!("  Timecode scale : {}", info.timecode_scale);
    println!("Pistes :");
    for t in &tracks {
        println!("  Piste {} : {} ({})", t.number, t.codec_id, t.name);
        if t.track_type == TRACKTYPE_VIDEO {
            println!("    Video : {}x{}", t.pixel_width, t.pixel_height);
        } else if t.track_type == TRACKTYPE_AUDIO {
            println!("    Audio : {:.0} Hz, {} canaux", t.sampling_freq, t.channels);
        }
    }
    Ok(())
}

fn list_ebml_ids(path: &std::path::Path) -> Result<()> {
    use crate::common::ebml::EbmlReader;
    use std::io::BufReader;

    let file = std::fs::File::open(path)?;
    let mut reader = BufReader::new(file);
    let mut ebml = EbmlReader::new(&mut reader);

    // Lister TOUS les IDs de premier niveau sans filtrer
    loop {
        let id = match ebml.read_element_id() { Ok(id) => id, Err(_) => break };
        let (size, _) = match ebml.read_element_size() { Ok(s) => s, Err(_) => break };
        println!("ID: 0x{:X}, size: {}", id, size);
        // Pour les éléments maîtres, lister les enfants (profondeur 1 seule)
        if size > 0 && size < 1_000_000_000 {
            let data = ebml.read_data(size)?;
            let mut sub = EbmlReader::new(std::io::Cursor::new(data));
            // Lister les 5 premiers enfants
            for i in 0..5 {
                let sub_id = match sub.read_element_id() { Ok(id) => id, Err(_) => break };
                let (sub_size, _) = match sub.read_element_size() { Ok(s) => s, Err(_) => break };
                println!("  child {}: ID: 0x{:X}, size: {}", i, sub_id, sub_size);
                let _ = sub.read_data(sub_size)?;
            }
        }
    }
    Ok(())
}