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

/// Les propriétés de Segment Information ne sont applicables qu'au sélecteur
/// `segment_info` (ou au sélecteur par défaut).
fn is_segment_info_property(prop: &Property) -> bool {
    matches!(
        prop.id,
        TITLE_ID
            | DATE_UTC_ID
            | SEGMENT_FILENAME_ID
            | PREV_FILENAME_ID
            | NEXT_FILENAME_ID
            | SEGMENT_UID_ID
            | PREV_UID_ID
            | NEXT_UID_ID
            | MUXINGAPP_ID
            | WRITINGAPP_ID
    )
}

/// Applique uniquement les changements du type de cible demandé.
/// Retourne true si au moins un changement a été appliqué.
fn apply_property_changes(
    master: &mut Element,
    args: &super::PropeditArgs,
    segment_info: bool,
) -> Result<bool> {
    let mut applied = false;
    for (change_type, specs) in [
        (ChangeType::Add, &args.adds),
        (ChangeType::Set, &args.sets),
        (ChangeType::Delete, &args.deletes),
    ] {
        for spec in specs {
            for change in parse_change_spec(change_type, spec)? {
                if is_segment_info_property(&change.prop) == segment_info {
                    apply_change(master, &change)?;
                    applied = true;
                }
            }
        }
    }
    Ok(applied)
}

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
    let (segment_size, _segment_size_unknown) = reader.read_element_size()?;
    
    // 4. Parcourir les éléments du segment pour trouver Tracks
    let segment_data = reader.read_data(segment_size)?;
    let mut segment_cursor = std::io::Cursor::new(segment_data);
    let mut segment_reader = EbmlReader::new(&mut segment_cursor);
    
    let mut info_element: Option<Element> = None;
    let mut track_entries: Vec<Element> = Vec::new();
    let segment_end = segment_size; // Position relative dans segment_data

    while segment_reader.position() < segment_end {
        let elem_id = segment_reader.read_element_id()?;
        let (elem_size, _unknown) = segment_reader.read_element_size()?;

        if matches!(elem_id, INFO_ID | TRACKS_ID) {
            let element_data = segment_reader.read_data(elem_size)?;
            if elem_id == INFO_ID {
                info_element = Some(Element {
                    id: INFO_ID,
                    data: None,
                    children: parse_children(&element_data)?,
                    file_pos: 0,
                    head_size: 0,
                });
            } else {
                let element_len = element_data.len() as u64;
                let mut tracks_cursor = std::io::Cursor::new(element_data);
                let mut tracks_reader = EbmlReader::new(&mut tracks_cursor);
                let tracks_end = tracks_reader.position() + element_len;

                while tracks_reader.position() < tracks_end {
                    let track_id = tracks_reader.read_element_id()?;
                    let (track_size, _) = tracks_reader.read_element_size()?;

                    if track_id == TRACKENTRY_ID {
                        let track_data = tracks_reader.read_data(track_size)?;
                        track_entries.push(Element {
                            id: TRACKENTRY_ID,
                            data: None,
                            children: parse_children(&track_data)?,
                            file_pos: 0,
                            head_size: 0,
                        });
                    } else {
                        let _ = tracks_reader.read_data(track_size)?;
                    }
                }
            }
        } else {
            let _ = segment_reader.read_data(elem_size)?;
        }
    }
    
    // 5. Appliquer les changements aux cibles demandées.
    let mut info_modified = false;
    let mut tracks_modified = false;
    let mut parsed_tracks = track_entries;

    let segment_info_requested = args.edits.is_empty()
        || args.edits.iter().any(|edit| {
            matches!(edit.to_ascii_lowercase().as_str(), "segment_info" | "segmentinfo" | "info")
        });
    if segment_info_requested {
        if let Some(info) = info_element.as_mut() {
            info_modified = apply_property_changes(info, args, true)?;
        }
    }

    for edit in &args.edits {
        if let Some(track_spec) = edit.strip_prefix("track:") {
            let selector = TrackSelector::parse(track_spec)?;
            let idx = find_track_index(&parsed_tracks, &selector)?.ok_or_else(|| {
                anyhow::anyhow!(
                    "No track corresponding to the edit specification '{}' was found. The file has not been modified.",
                    track_spec
                )
            })?;
            tracks_modified |= apply_property_changes(&mut parsed_tracks[idx], args, false)?;
        }
    }

    // 6. Réécrire uniquement les éléments modifiés dans le Segment.
    if info_modified || tracks_modified {
        rewrite_file_in_place(
            file,
            info_modified.then_some(info_element.as_ref().unwrap()),
            tracks_modified.then_some(&parsed_tracks),
        )?;
    }

    println!("The changes are written to the file.");
    println!("Done.");

    Ok(())
}

/// Remplace `Info` et/ou `Tracks` dans le Segment. Les autres éléments sont
/// recopiés sans réencodage de leurs données.
fn rewrite_file_in_place(
    file: &Path,
    info: Option<&Element>,
    tracks: Option<&[Element]>,
) -> Result<()> {
    let data = std::fs::read(file)?;
    let mut cursor = std::io::Cursor::new(&data);
    let mut reader = EbmlReader::new(&mut cursor);

    let ebml_id = reader.read_element_id()?;
    if ebml_id != EBML_HEADER_ID {
        bail!("Pas un Matroska");
    }
    let (ebml_size, _) = reader.read_element_size()?;
    let mut out = Vec::new();
    out.extend(data[..reader.position() as usize].iter().copied());
    out.extend(reader.read_data(ebml_size)?);

    let segment_id = reader.read_element_id()?;
    if segment_id != SEGMENT_ID {
        bail!("Pas un Matroska");
    }
    let (segment_size, _) = reader.read_element_size()?;

    let segment_start = reader.position() as usize;
    let segment_data = &data[segment_start..segment_start + segment_size as usize];
    let mut segment_cursor = std::io::Cursor::new(segment_data);
    let mut segment_reader = EbmlReader::new(&mut segment_cursor);
    let mut segment_out = Vec::new();

    while (segment_reader.position() as usize) < segment_data.len() {
        let element_start = segment_reader.position() as usize;
        let elem_id = segment_reader.read_element_id()?;
        let (elem_size, _) = segment_reader.read_element_size()?;
        let content_start = segment_reader.position() as usize;
        let content_end = content_start + elem_size as usize;
        let _content = segment_reader.read_data(elem_size)?;

        let replacement = match elem_id {
            INFO_ID if info.is_some() => Some(serialize_element(info.unwrap())),
            TRACKS_ID if tracks.is_some() => {
                let mut body = Vec::new();
                for track in tracks.unwrap() {
                    body.extend(serialize_element(track));
                }
                Some(serialize_element(&Element {
                    id: TRACKS_ID,
                    data: None,
                    children: parse_children(&body)?,
                    file_pos: 0,
                    head_size: 0,
                }))
            }
            _ => None,
        };

        if let Some(replacement) = replacement {
            segment_out.extend(replacement);
        } else {
            segment_out.extend_from_slice(&segment_data[element_start..content_end]);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::matroska::{read_clusters, read_tracks, TrackInfo};
    use crate::common::mkv_writer::MkvWriter;
    use crate::propedit::PropeditArgs;
    use std::io::Cursor;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEST_FILE: AtomicU64 = AtomicU64::new(0);

    fn test_file(name: &str) -> PathBuf {
        let serial = NEXT_TEST_FILE.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "mkvtoolnix-rs-{}-{}-{}.mkv",
            name,
            std::process::id(),
            serial
        ))
    }

    fn args(file: PathBuf, edit: &str, set: &str) -> PropeditArgs {
        PropeditArgs {
            file: Some(file),
            edits: vec![edit.to_string()],
            adds: Vec::new(),
            sets: vec![set.to_string()],
            deletes: Vec::new(),
            tags: Vec::new(),
            chapters: Vec::new(),
            add_attachments: Vec::new(),
            replace_attachments: Vec::new(),
            delete_attachments: Vec::new(),
            add_track_statistics: false,
            delete_track_statistics: false,
            list_property_names: false,
        }
    }

    fn write_fixture(path: &Path) {
        let track = TrackInfo {
            number: 1,
            uid: 1,
            track_type: TRACKTYPE_VIDEO,
            codec_id: "V_MPEG4/ISO/AVC".to_string(),
            codec_private: Vec::new(),
            name: "before".to_string(),
            language: String::new(),
            pixel_width: 640,
            pixel_height: 360,
            sampling_freq: 0.0,
            channels: 0,
            bitrate: 0,
            default_duration: 0,
            default_decodable: true,
        };
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut writer = MkvWriter::new(&mut cursor);
            writer.write_ebml_header().unwrap();
            writer.begin_segment().unwrap();
            writer.write_info(1_000_000, 13_346_000, "before-app").unwrap();
            writer.write_tracks(&[track]).unwrap();
            // Timecode = 0, sans block : suffisant pour vérifier la conservation du cluster.
            writer.write_cluster_raw(&[0xE7, 0x81, 0x00]).unwrap();
            writer.finish().unwrap();
        }
        std::fs::write(path, cursor.into_inner()).unwrap();
    }

    #[test]
    fn segment_info_set_updates_the_info_element() {
        let path = test_file("segment-info");
        write_fixture(&path);

        edit_file(&path, &args(path.clone(), "segment_info", "muxing-application=StatusProbe"))
            .unwrap();

        let (info, _) = read_tracks(&path).unwrap();
        assert_eq!(info.muxing_app, "StatusProbe");
    }

    #[test]
    fn default_target_is_segment_info() {
        let path = test_file("default-segment-info");
        write_fixture(&path);
        let mut command_args = args(path.clone(), "segment_info", "title=DefaultTarget");
        command_args.edits.clear();

        edit_file(&path, &command_args).unwrap();

        let data = std::fs::read(&path).unwrap();
        assert!(data.windows(b"DefaultTarget".len()).any(|w| w == b"DefaultTarget"));
    }

    #[test]
    fn mixed_targets_update_info_and_track() {
        let path = test_file("mixed-targets");
        write_fixture(&path);
        let mut command_args = args(
            path.clone(),
            "segment_info",
            "muxing-application=StatusProbe",
        );
        command_args.edits.push("track:1".to_string());
        command_args.sets.push("name=after".to_string());

        edit_file(&path, &command_args).unwrap();

        let (info, tracks) = read_tracks(&path).unwrap();
        assert_eq!(info.muxing_app, "StatusProbe");
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].name, "after");
    }

    #[test]
    fn track_set_preserves_tracks_structure_and_clusters() {
        let path = test_file("track-structure");
        write_fixture(&path);

        edit_file(&path, &args(path.clone(), "track:1", "name=after"))
            .unwrap();

        let (_, tracks) = read_tracks(&path).unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].name, "after");
        assert_eq!(read_clusters(&path).unwrap().len(), 1);
    }
}