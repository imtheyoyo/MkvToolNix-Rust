//! Moteur d'édition en place pour mkvpropedit.
//!
//! Implémentation : tout-en-mémoire. On lit le fichier, on parse l'arbre EBML,
//! on applique les changements (add/set/delete), puis on réécrit le fichier complet.

use anyhow::{bail, Result};
use std::collections::HashMap;
use std::path::Path;

use super::{Element, Property, EbmlType, property_table, semantic_table, actual_name};
use crate::common::ids::*;
use crate::common::ebml::{EbmlReader, decode_vint_data, encode_element_id, encode_vint_size};

// ============================================================================
// Sélecteur de piste
// ============================================================================

/// Mode de sélection d'une piste.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackSelectionMode {
    ByPosition,      // track:n
    ByUid,           // track:=uid
    ByNumber,        // track:@number
    ByTypeAndPosition, // track:a1, track:v2, etc.
}

/// Sélecteur de piste parsé.
#[derive(Debug, Clone)]
pub struct TrackSelector {
    pub mode: TrackSelectionMode,
    pub param: u64,
    pub track_type: Option<u64>, // Pour ByTypeAndPosition
}

impl TrackSelector {
    /// Parse un sélecteur de piste (ex. "1", "=123", "@5", "a1", "v2").
    pub fn parse(spec: &str) -> Result<Self> {
        if spec.is_empty() {
            return Ok(Self {
                mode: TrackSelectionMode::ByPosition,
                param: 0,
                track_type: None,
            });
        }

        let bytes = spec.as_bytes();
        let first = bytes[0];

        match first {
            b'=' => {
                // track:=uid
                let uid_str = &spec[1..];
                let uid = parse_uint(uid_str)?;
                Ok(Self {
                    mode: TrackSelectionMode::ByUid,
                    param: uid,
                    track_type: None,
                })
            }
            b'@' => {
                // track:@number
                let num_str = &spec[1..];
                let num = parse_uint(num_str)?;
                Ok(Self {
                    mode: TrackSelectionMode::ByNumber,
                    param: num,
                    track_type: None,
                })
            }
            b'a' | b'v' | b's' | b'b' => {
                // track:a1, track:v2, track:s3, track:b4
                let track_type = match first {
                    b'a' => TRACKTYPE_AUDIO,
                    b'v' => TRACKTYPE_VIDEO,
                    b's' => TRACKTYPE_TEXT,
                    b'b' => TRACKTYPE_BUTTONS,
                    _ => bail!("Type de piste invalide dans le sélecteur"),
                };
                let pos_str = &spec[1..];
                let pos = parse_uint(pos_str)?;
                Ok(Self {
                    mode: TrackSelectionMode::ByTypeAndPosition,
                    param: pos,
                    track_type: Some(track_type),
                })
            }
            _ if first.is_ascii_digit() => {
                // track:n (position)
                let pos = parse_uint(spec)?;
                Ok(Self {
                    mode: TrackSelectionMode::ByPosition,
                    param: pos,
                    track_type: None,
                })
            }
            _ => bail!("Sélecteur de piste invalide: {}", spec),
        }
    }
}

// ============================================================================
// Parsing des valeurs
// ============================================================================

fn parse_uint(s: &str) -> Result<u64> {
    s.trim().parse::<u64>().map_err(|_| anyhow::anyhow!("Valeur entière invalide: {}", s))
}

fn parse_bool(s: &str) -> Result<bool> {
    let lower = s.trim().to_lowercase();
    match lower.as_str() {
        "0" | "false" | "no" | "off" => Ok(false),
        "1" | "true" | "yes" | "on" => Ok(true),
        _ => bail!("Valeur booléenne invalide: {}", s),
    }
}

fn parse_float(s: &str) -> Result<f64> {
    s.trim().parse::<f64>().map_err(|_| anyhow::anyhow!("Valeur flottante invalide: {}", s))
}

/// Convertit une valeur en données EBML brutes selon le type de propriété.
fn encode_value(prop: &Property, value: &str) -> Result<Vec<u8>> {
    match prop.ptype {
        EbmlType::UInt => {
            let v = parse_uint(value)?;
            Ok(encode_uint_be(v))
        }
        EbmlType::Bool => {
            let b = parse_bool(value)?;
            Ok(encode_uint_be(if b { 1 } else { 0 }))
        }
        EbmlType::Float => {
            let f = parse_float(value)?;
            Ok(encode_float_be(f))
        }
        EbmlType::String | EbmlType::UString => Ok(value.as_bytes().to_vec()),
        EbmlType::Binary => {
            // Attendu en hexadécimal (ex. "00112233...")
            if value.len() % 2 != 0 {
                bail!("Valeur binaire hexadécimale invalide (longueur impaire)");
            }
            let mut bytes = Vec::with_capacity(value.len() / 2);
            for i in (0..value.len()).step_by(2) {
                let byte = u8::from_str_radix(&value[i..i + 2], 16)
                    .map_err(|_| anyhow::anyhow!("Valeur binaire hexadécimale invalide"))?;
                bytes.push(byte);
            }
            Ok(bytes)
        }
        EbmlType::Int => {
            let v = value.trim().parse::<i64>()
                .map_err(|_| anyhow::anyhow!("Valeur entière signée invalide: {}", value))?;
            Ok(encode_signed_be(v))
        }
        EbmlType::Date => {
            bail!("Le type Date nécessite un parsing ISO 8601 complet (non implémenté)");
        }
    }
}

fn encode_uint_be(value: u64) -> Vec<u8> {
    let full = value.to_be_bytes();
    let mut start = 0;
    while start < 7 && full[start] == 0 {
        start += 1;
    }
    full[start..].to_vec()
}

fn encode_signed_be(value: i64) -> Vec<u8> {
    let full = value.to_be_bytes();
    let mut start = 0;
    // Tronquer les octets de tête inutiles (0x00 pour positif, 0xFF pour négatif)
    while start < 7 {
        let cur = full[start];
        let next = full[start + 1];
        if (cur == 0x00 || cur == 0xFF) && ((next & 0x80) == (cur & 0x80)) {
            start += 1;
        } else {
            break;
        }
    }
    full[start..].to_vec()
}

fn encode_float_be(value: f64) -> Vec<u8> {
    value.to_be_bytes().to_vec()
}

// ============================================================================
// Application des changements
// ============================================================================

/// Applique un changement (add/set/delete) à un élément maître.
fn apply_change(master: &mut Element, change: &Change) -> Result<()> {
    match change.change_type {
        ChangeType::Add => apply_add(master, change),
        ChangeType::Set => apply_set(master, change),
        ChangeType::Delete => apply_delete(master, change),
    }
}

/// Ajoute une nouvelle propriété.
fn apply_add(master: &mut Element, change: &Change) -> Result<()> {
    // Vérifier l'unicité si requis
    let sem_table = semantic_table();
    if let Some(&(unique, _mandatory)) = sem_table.get(change.prop.name) {
        if unique {
            // Chercher si l'élément existe déjà dans le conteneur cible
            let container = property_container(master, &change.prop)?;
            for child in container {
                if child.id == change.prop.id {
                    bail!("This property is unique. More instances cannot be added in '{}'. The file has not been modified.", change.spec);
                }
            }
        }
    }

    // Encoder la valeur
    let data = encode_value(&change.prop, &change.value)?;

    // Créer le nouvel élément dans le conteneur approprié
    let new_element = Element::simple(change.prop.id, data);
    let container = property_container(master, &change.prop)?;
    container.push(new_element);

    Ok(())
}

/// Définit (remplace) une ou plusieurs propriétés.
fn apply_set(master: &mut Element, change: &Change) -> Result<()> {
    let data = encode_value(&change.prop, &change.value)?;

    let container = property_container(master, &change.prop)?;
    let mut found = false;
    for child in container.iter_mut() {
        if child.id == change.prop.id {
            child.data = Some(data.clone());
            found = true;
        }
    }

    if !found {
        // Si aucune occurrence trouvée, ajouter (comme make_change_for_language)
        apply_add(master, change)?;
    }

    Ok(())
}

/// Supprime toutes les occurrences d'une propriété.
fn apply_delete(master: &mut Element, change: &Change) -> Result<()> {
    // Vérifier si l'élément est obligatoire
    let sem_table = semantic_table();
    if let Some(&(_unique, mandatory)) = sem_table.get(change.prop.name) {
        if mandatory {
            bail!("This property is mandatory and cannot be deleted in '{}'. The file has not been modified.", change.spec);
        }
    }

    // Supprimer toutes les occurrences dans le conteneur cible
    let container = property_container(master, &change.prop)?;
    container.retain(|child| child.id != change.prop.id);

    Ok(())
}

// ============================================================================
// Change (représente une opération d'édition)
// ============================================================================

/// Type de changement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeType {
    Add,
    Set,
    Delete,
}

/// Une opération d'édition (add/set/delete d'une propriété).
#[derive(Debug, Clone)]
pub struct Change {
    pub change_type: ChangeType,
    pub prop: Property,
    pub value: String,
    pub spec: String, // Pour les messages d'erreur (ex. "--set name=value")
}

// ============================================================================
// Parsing des spécifications CLI
// ============================================================================

/// Parse une spécification d'édition (ex. "name=value", "track-uid=123").
pub fn parse_change_spec(change_type: ChangeType, spec: &str) -> Result<Vec<Change>> {
    if change_type == ChangeType::Delete {
        // Pour delete, le spec est simplement le nom de la propriété
        let prop_table = property_table();
        let prop = prop_table.iter().find(|p| p.name == spec).cloned();
        let prop = prop.ok_or_else(|| anyhow::anyhow!("The name '{}' is not a valid property name for the current edit specification in '--delete {}'.", spec, spec))?;

        Ok(vec![Change {
            change_type,
            prop,
            value: String::new(),
            spec: format!("--delete {}", spec),
        }])
    } else {
        // Pour add/set, le spec est "name=value"
        let parts: Vec<&str> = spec.splitn(2, '=').collect();
        if parts.len() != 2 {
            bail!("Invalid change spec (missing value) in '{}'.", spec);
        }

        let name = parts[0];
        let value = parts[1];

        // Gérer les langues spéciales (language, language-ietf)
        if name == "language" || name == "language-ietf" {
            return parse_language_change(change_type, name, value, spec);
        }

        let prop_table = property_table();
        let actual = actual_name(name);
        let prop = prop_table.iter().find(|p| p.name == actual).cloned();
        let prop = prop.ok_or_else(|| anyhow::anyhow!("The name '{}' is not a valid property name for the current edit specification in '{}'.", name, spec))?;

        Ok(vec![Change {
            change_type,
            prop,
            value: value.to_string(),
            spec: spec.to_string(),
        }])
    }
}

/// Parse un changement de langue (language ou language-ietf).
fn parse_language_change(change_type: ChangeType, name: &str, value: &str, spec: &str) -> Result<Vec<Change>> {
    // TODO: Implémenter la conversion BCP 47 -> ISO 639-2 et format()
    // Pour l'instant, on suppose que la valeur est déjà au bon format
    let prop_table = property_table();
    let prop_id = if name == "language" { LANGUAGE_ID } else { LANGUAGE_IETF_ID };
    let prop = prop_table.iter().find(|p| p.id == prop_id).cloned();
    let prop = prop.ok_or_else(|| anyhow::anyhow!("Propriété de langue introuvable"))?;

    Ok(vec![Change {
        change_type,
        prop,
        value: value.to_string(),
        spec: spec.to_string(),
    }])
}

// ============================================================================
// Sérialisation : convertir un arbre Element en octets EBML
// ============================================================================

/// Sérialise un élément EBML (avec ses enfants) en octets.
fn serialize_element(elem: &Element) -> Vec<u8> {
    let mut out = Vec::new();
    
    // ID (big-endian brut)
    out.extend(encode_element_id(elem.id));
    
    if let Some(data) = &elem.data {
        // Élément simple : taille + données
        out.extend(encode_vint_size(data.len() as u64));
        out.extend(data);
    } else {
        // Élément maître : sérialiser tous les enfants récursivement
        let mut children_bytes = Vec::new();
        for child in &elem.children {
            children_bytes.extend(serialize_element(child));
        }
        out.extend(encode_vint_size(children_bytes.len() as u64));
        out.extend(children_bytes);
    }
    
    out
}

// ============================================================================
// Parsing récursif de l'arbre EBML
// ============================================================================

/// Table des IDs qui sont des maîtres (ont des enfants).
fn is_master_element(id: u64) -> bool {
    matches!(id,
        EBML_HEADER_ID | MATROSKA_ID | SEGMENT_ID | INFO_ID | TRACKS_ID | TAGS_ID |
        TAG_ID | TARGETS_ID | SIMPLETAG_ID | ATTACHMENTS_ID | ATTACHED_FILE_ID |
        CHAPTERS_ID | EDITION_ENTRY_ID | CHAPTER_ATOM_ID | CHAPTER_DISPLAY_ID |
        CUES_ID | CUE_POINT_ID | CUE_TRACK_POSITIONS_ID | CLUSTER_ID | BLOCKGROUP_ID |
        TRACKENTRY_ID | VIDEO_ID | AUDIO_ID | VIDEO_COLOUR_ID | VIDEO_PROJECTION_ID |
        VIDEO_COLOUR_MASTER_META_ID
    )
}

/// Parse le CONTENU d'un élément maître (séquence d'éléments enfants).
/// Chaque enfant dont l'ID est un maître est récursivement délacé.
fn parse_children(data: &[u8]) -> Result<Vec<Element>> {
    let mut cursor = std::io::Cursor::new(data);
    let mut reader = EbmlReader::new(&mut cursor);
    let mut children = Vec::new();
    let mut bytes_read = 0u64;

    while bytes_read < data.len() as u64 {
        let child_id = reader.read_element_id()?;
        let child_id_len = reader.position() - bytes_read;
        let (child_size, _unknown) = reader.read_element_size()?;
        let child_size_len = reader.position() - bytes_read - child_id_len;
        let child_data = reader.read_data(child_size)?;

        let child_elem = if is_master_element(child_id) {
            Element {
                id: child_id,
                data: None,
                children: parse_children(&child_data)?,
                file_pos: 0,
                head_size: 0,
            }
        } else {
            Element::simple(child_id, child_data)
        };

        children.push(child_elem);
        bytes_read += child_id_len + child_size_len + child_size;
    }

    Ok(children)
}

/// Cherche récursivement un enfant maître portant l'ID donné.
fn find_child_master_mut(elem: &mut Element, id: u64) -> Option<&mut Element> {
    for child in elem.children.iter_mut() {
        if child.id == id {
            return Some(child);
        }
        if let Some(found) = find_child_master_mut(child, id) {
            return Some(found);
        }
    }
    None
}

/// Retourne le conteneur (liste d'enfants) où doit vivre une propriété,
/// en traversant les maîtres requis (sub_master_id, sub_sub_master_id, ...).
fn property_container<'a>(track: &'a mut Element, prop: &Property) -> Result<&'a mut Vec<Element>> {
    let mut current: &mut Element = track;
    for required in [prop.sub_master_id, prop.sub_sub_master_id, prop.sub_sub_sub_master_id] {
        if let Some(id) = required {
            current = find_child_master_mut(current, id)
                .ok_or_else(|| anyhow::anyhow!("Maître requis introuvable (ID {:#x})", id))?;
        } else {
            break;
        }
    }
    Ok(&mut current.children)
}

// ============================================================================
// Édition complète d'un fichier
// ============================================================================

/// Édite un fichier Matroska en place selon les spécifications CLI.
pub fn edit_file(file: &Path, args: &super::PropeditArgs) -> Result<()> {
    // 1. Vérifier l'unicité des propriétés dans les specs --add
    let sem_table = semantic_table();
    let mut seen_unique: std::collections::HashSet<&str> = std::collections::HashSet::new();
    
    for spec in &args.adds {
        let parts: Vec<&str> = spec.splitn(2, '=').collect();
        if parts.len() == 2 {
            let name = parts[0];
            if let Some(&(unique, _mandatory)) = sem_table.get(name) {
                if unique {
                    if seen_unique.contains(name) {
                        // Deuxième occurrence d'une propriété unique : refuser
                        println!("Error: This property is unique. More instances cannot be added in '--add {}'. The file has not been modified.", spec);
                        std::process::exit(2);
                    }
                    seen_unique.insert(name);
                }
            }
        }
    }
    
    // 2. Lire le fichier en mémoire
    let data = std::fs::read(file)?;
    
    // 3. Parser la structure EBML
    let mut cursor = std::io::Cursor::new(data);
    let mut reader = EbmlReader::new(&mut cursor);
    
    // Sauter l'EBML header
    let ebml_id = reader.read_element_id()?;
    if ebml_id != EBML_HEADER_ID {
        println!("Error: The file '{}' is not a Matroska file or it could not be found.", file.display());
        std::process::exit(2);
    }
    let (ebml_size, _) = reader.read_element_size()?;
    let _ebml_data = reader.read_data(ebml_size)?;
    
    // Lire le Segment
    let segment_id = reader.read_element_id()?;
    if segment_id != SEGMENT_ID {
        println!("Error: The file '{}' is not a Matroska file or it could not be found.", file.display());
        std::process::exit(2);
    }
    let (segment_size, segment_size_unknown) = reader.read_element_size()?;
    
    // 4. Parcourir les éléments du segment pour trouver Tracks
    let segment_data = reader.read_data(segment_size)?;
    let mut segment_cursor = std::io::Cursor::new(segment_data);
    let mut segment_reader = EbmlReader::new(&mut segment_cursor);
    
    let mut track_entries: Vec<Element> = Vec::new();
    let segment_end = segment_size; // Position relative dans segment_data
    
    while segment_reader.position() < segment_end {
        let pos_before_id = segment_reader.position();
        let elem_id = segment_reader.read_element_id()?;
        let (elem_size, _unknown) = segment_reader.read_element_size()?;
        
        if elem_id == TRACKS_ID {
            // Trouvé Tracks : extraire les TrackEntry, puis on n'a plus besoin
            // de parcourir le reste du segment (recopié brut à la réécriture).
            let tracks_data = segment_reader.read_data(elem_size)?;
            let tracks_len = tracks_data.len() as u64;
            
            let mut tracks_cursor = std::io::Cursor::new(tracks_data);
            let mut tracks_reader = EbmlReader::new(&mut tracks_cursor);
            let tracks_end = tracks_reader.position() + tracks_len;
            
            while tracks_reader.position() < tracks_end {
                let track_id = tracks_reader.read_element_id()?;
                let (track_size, _) = tracks_reader.read_element_size()?;
                
                if track_id == TRACKENTRY_ID {
                    let track_data = tracks_reader.read_data(track_size)?;
                    // Parser le CONTENU du TrackEntry (ses enfants) en arbre
                    let track_elem = Element {
                        id: TRACKENTRY_ID,
                        data: None,
                        children: parse_children(&track_data)?,
                        file_pos: 0,
                        head_size: 0,
                    };
                    track_entries.push(track_elem);
                } else {
                    // Sauter les autres éléments
                    let _ = tracks_reader.read_data(track_size)?;
                }
            }
            break;
        } else {
            // Sauter les autres éléments du segment
            let _ = segment_reader.read_data(elem_size)?;
        }
    }
    
    // 5. Appliquer les changements aux TrackEntry
    //    Les TrackEntry sont déjà parsés en arbres (parse_children).
    let mut tracks_modified = false;
    let mut parsed_tracks: Vec<Element> = track_entries.clone();

    for edit in &args.edits {
        if let Some(track_spec) = edit.strip_prefix("track:") {
            let selector = TrackSelector::parse(track_spec)?;

            if let Some(idx) = find_track_index(&parsed_tracks, &selector)? {
                // Appliquer les changements sur l'arbre de la piste
                for spec in &args.adds {
                    let changes = parse_change_spec(ChangeType::Add, spec)?;
                    for change in changes {
                        apply_change(&mut parsed_tracks[idx], &change)?;
                    }
                }
                for spec in &args.sets {
                    let changes = parse_change_spec(ChangeType::Set, spec)?;
                    for change in changes {
                        apply_change(&mut parsed_tracks[idx], &change)?;
                    }
                }
                for spec in &args.deletes {
                    let changes = parse_change_spec(ChangeType::Delete, spec)?;
                    for change in changes {
                        apply_change(&mut parsed_tracks[idx], &change)?;
                    }
                }
                tracks_modified = true;
            } else {
                // Piste inexistante pour un sélecteur track:
                println!("Error: No track corresponding to the edit specification '{}' was found. The file has not been modified.", track_spec);
                std::process::exit(2);
            }
        }
    }

    // 6. Réécrire le fichier en place
    if tracks_modified {
        rewrite_file_in_place(file, &parsed_tracks)?;
    }

    println!("The changes are written to the file.");
    println!("Done.");

    Ok(())
}

/// Réécrit le fichier en place : Header EBML intact, Segment avec Tracks
/// remplacés par les arbres modifiés, Cluster etc. recopiés tels quels.
fn rewrite_file_in_place(file: &Path, tracks: &[Element]) -> Result<()> {
    let data = std::fs::read(file)?;
    let mut cursor = std::io::Cursor::new(data);
    let mut reader = EbmlReader::new(&mut cursor);

    // --- Header EBML : recopié tel quel ---
    let ebml_id = reader.read_element_id()?;
    if ebml_id != EBML_HEADER_ID {
        bail!("Pas un Matroska");
    }
    let (ebml_size, _) = reader.read_element_size()?;
    let mut out = Vec::new();
    out.extend(encode_element_id(EBML_HEADER_ID));
    out.extend(encode_vint_size(ebml_size));
    out.extend(reader.read_data(ebml_size)?);

    // --- Segment ---
    let segment_id = reader.read_element_id()?;
    if segment_id != SEGMENT_ID {
        bail!("Pas un Matroska");
    }
    let (segment_size, _) = reader.read_element_size()?;

    // Position de début des données du segment
    let segment_data_start = out.len() as u64 + encode_vint_size(segment_size).len() as u64;
    let _ = segment_data_start;

    // On reconstruit le segment : on parcourt ses éléments enfants ;
    // l'élément Tracks est remplacé par nos arbres modifiés, tout le reste
    // (Info, Tags, Chapters, Clusters...) est recopié brut.
    let mut tracks_replaced = false;
    let mut segment_out = Vec::new();

    // Pour recopier le reste du segment brut, on relit le fichier depuis le début
    // avec un curseur positionné après l'en-tête du segment.
    let mut file_cursor = std::io::Cursor::new(std::fs::read(file)?);
    let mut file_reader = EbmlReader::new(&mut file_cursor);
    // Sauter EBML header
    let _ = file_reader.read_element_id()?;
    let (es, _) = file_reader.read_element_size()?;
    let _ = file_reader.read_data(es)?;
    // Sauter Segment ID + taille
    let _ = file_reader.read_element_id()?;
    let (ss, _) = file_reader.read_element_size()?;

    let mut bytes_read = 0u64;
    while bytes_read < ss {
        let elem_id = file_reader.read_element_id()?;
        let (elem_size, _) = file_reader.read_element_size()?;

        if elem_id == TRACKS_ID && !tracks_replaced {
            // Remplacer par nos pistes modifiées
            let mut tracks_body = Vec::new();
            for track in tracks {
                tracks_body.extend(serialize_element(track));
            }
            segment_out.extend(encode_element_id(TRACKS_ID));
            segment_out.extend(encode_vint_size(tracks_body.len() as u64));
            segment_out.extend(tracks_body);
            tracks_replaced = true;
            bytes_read += elem_size + (encode_element_id(TRACKS_ID).len() as u64) + (encode_vint_size(elem_size).len() as u64);
        } else {
            // Recopier l'élément brut (ID + taille + données)
            let mut buf = Vec::new();
            buf.extend(encode_element_id(elem_id));
            buf.extend(encode_vint_size(elem_size));
            buf.extend(file_reader.read_data(elem_size)?);
            segment_out.extend(buf);
            bytes_read += elem_size + (encode_element_id(elem_id).len() as u64) + (encode_vint_size(elem_size).len() as u64);
        }
    }

    out.extend(encode_element_id(SEGMENT_ID));
    out.extend(encode_vint_size(segment_out.len() as u64));
    out.extend(segment_out);

    std::fs::write(file, out)?;
    Ok(())
}

/// Trouve l'index d'une piste dans la liste selon le sélecteur.
/// Les sélecteurs par position/type sont 1-BASED (comme l'oracle : track:1 = 1ère piste).
fn find_track_index(tracks: &[Element], selector: &TrackSelector) -> Result<Option<usize>> {
    match selector.mode {
        TrackSelectionMode::ByPosition => {
            // param est 1-based : track:1 -> index 0
            if selector.param >= 1 && (selector.param as usize) <= tracks.len() {
                Ok(Some(selector.param as usize - 1))
            } else {
                Ok(None)
            }
        }
        TrackSelectionMode::ByUid => {
            for (i, entry) in tracks.iter().enumerate() {
                for child in &entry.children {
                    if child.id == TRACKUID_ID {
                        if let Some(data) = &child.data {
                            if data.len() == 8 {
                                let uid = u64::from_be_bytes(data[..8].try_into().unwrap());
                                if uid == selector.param {
                                    return Ok(Some(i));
                                }
                            }
                        }
                    }
                }
            }
            Ok(None)
        }
        TrackSelectionMode::ByNumber => {
            for (i, entry) in tracks.iter().enumerate() {
                for child in &entry.children {
                    if child.id == TRACK_NUMBER_ID {
                        if let Some(data) = &child.data {
                            let num = decode_vint_data(data);
                            if num == selector.param {
                                return Ok(Some(i));
                            }
                        }
                    }
                }
            }
            Ok(None)
        }
        TrackSelectionMode::ByTypeAndPosition => {
            // param est 1-based parmi les pistes de ce type (comme l'oracle).
            // Le préfixe 's' (subtitles) couvre text et sous-titres.
            if selector.param >= 1 {
                let mut count = 0usize;
                for (i, entry) in tracks.iter().enumerate() {
                    let tt = track_type_of(entry);
                    let matches = if selector.track_type == Some(TRACKTYPE_TEXT) {
                        tt == Some(TRACKTYPE_TEXT) || tt == Some(TRACKTYPE_SUBTITLES)
                    } else {
                        tt == selector.track_type
                    };
                    if matches {
                        count += 1;
                        if count as u64 == selector.param {
                            return Ok(Some(i));
                        }
                    }
                }
            }
            Ok(None)
        }
    }
}

/// Retourne le TrackType d'une piste (lu dans l'enfant TrackType, défaut video).
fn track_type_of(entry: &Element) -> Option<u64> {
    for child in &entry.children {
        if child.id == TRACKTYPE_ID {
            if let Some(data) = &child.data {
                // Valeur EN DUR dans l'élément (pas de décodage VINT du contenu)
                let value = data.iter().rev().enumerate().fold(0u64, |acc, (i, &b)| acc | ((b as u64) << (8 * i)));
                return Some(value);
            }
        }
    }
    Some(TRACKTYPE_VIDEO) // défaut libmatroska
}