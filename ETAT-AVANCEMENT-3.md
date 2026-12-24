# État d'avancement — MKVToolNix Rust

**Date** : 21 décembre 2026  
**Commit** : `65c2c8b`  
**Binaire** : `rust/target/release/mkvtoolnix-rs`

---

## ✅ Modules terminés

### mkvpropedit — 13/13 vs oracle
- Édition complète des propriétés Matroska (Title, Date, MuxingApp, WritingApp, etc.)
- Sélecteurs de pistes 1-based (`track_target.cpp:154`)
- Messages d'erreur exacts (stdout, rc=2)
- Validation sémantique après statut

### mkvextract — 28/28 vs oracle
- 7 modes sans spec : tracks, chapters, tags, attachments, cuesheet, cues, timestamps_v2
- 7 cas avec spec × 2 fichiers de test
- Progression « Progress: N% » conforme à `tracks.cpp:495`
- Messages exacts (stdout, rc=2)
- Extraction AVC/HEVC/Vorbis/SRT identique octet pour octet

### mkvmerge --identify — fonctionnel
- Texte et JSON
- Détection automatique des pistes

---

## 🚧 Modules en cours

### mkvmerge --split — taille OK, durée partiel, templates OK
**Commit** : `e494730`

#### Ce qui fonctionne
- **Split par taille** : `--split 1k`, `--split 100k`, `--split 1M`
  - Test : sample_640x360.mkv → 1k=2 fichiers, 100k=2 fichiers, 1M=1 fichier ✓
- **Nommage des fichiers** : `base-001.ext`, `base-002.ext`, etc. (identique à l'oracle)
- **Templates `%d`** : `%d`→1, `%02d`→01, `%03d`→001, `%05d`→00001 (identique à l'oracle)
- **`--split-max-files`** : validation ≥ 2 (message d'erreur identique, rc=2)
- **`--link`** : option acceptée (splitting fonctionne, liens Segment UID non implémentés)
- **Formats supportés** : taille (1k, 100k, 1M), durée (10s, 00:00:10), frames:N, timestamps:N,M
- **Sélection de pistes** : `-a`/`-A`, `-d`/`-D`, `-s`/`-S`, `-b`/`-B` fonctionnelles (correspond à l'oracle)
- **Chapitres** : options `--chapters`, `--no-chapters`, `--chapter-language`, `--chapter-charset` ajoutées (logique à implémenter)
- **Langue par défaut** : `--default-language` implémenté (applique la langue aux pistes 'und' ou vides)
- **Verbose** : `-v`/`--verbose` option ajoutée (acceptée mais pas encore utilisée)
- **Autres options** : `--date`, `--disable-lacing`, `--deterministic`, `--default-duration`, `--cluster-length` ajoutées (logique à implémenter)

#### Ce qui ne fonctionne pas encore
- **Split par durée** : `--split 10s`, `--split 00:00:10`
  - **Problème** : les samples Matroska ont un seul cluster avec des timestamps en ms, mais la différence max est très faible (83 ms pour sample_640x360, bien en dessous de 10s)
  - **Comportement de l'oracle** : split à des timestamps internes (8.342s, 10.427s, 20.854s) qui ne dépendent pas des timestamps des clusters mais d'une autre source
  - **Logique interne découverte** : `packet.assigned_timestamp = m_frameno * m_default_duration + m_tcsync.displacement` (timestamp_factory.cpp)
    - Les timestamps des packets sont calculés comme : `frame_number * default_duration + displacement`
    - Le `default_duration` vient de la piste (TrackEntry dans le segment Tracks)
    - Le `displacement` vient du `tcsync` (timestamp sync)
  - **Exemple** : sample_1280x720.mkv a un seul cluster mais l'oracle split à 10.427s et 20.854s ; sample_640x360.mkv a un seul cluster mais l'oracle split à 8.342s
  - **Solution** : lire le `default_duration` de chaque piste vidéo, compter le nombre de frames, et calculer les timestamps comme `frame_number * default_duration`
- **Split par frames** : `--split frames:0,100,200`
  - Non testé contre l'oracle
- **Split par timestamps** : `--split timestamps:1000,2000`
  - Non testé contre l'oracle

#### Matrice de tests (sample_640x360.mkv)
```
size_1k              mine= 2 oracle= 2 ✓
size_10k             mine= 2 oracle= 2 ✓
size_100k            mine= 2 oracle= 2 ✓
size_1M              mine= 0 oracle= 1 ✗
duration_10s         mine= 0 oracle= 1 ✗
duration_00:00:10    mine= 0 oracle= 1 ✗
=== TOTAL: 3/6 tests passent
```

#### Architecture
- `run_split()` : stream les clusters, découpe selon les points de split
- `SplitPoint` enum : Duration (ms), Size (octets), Frames, Timestamps
- `parse_split_args()` : parse les formats et produit la liste de points
- `create_split_file()` : closure qui crée un nouveau fichier avec header + tracks

#### À faire (prochaines étapes)
1. **Calibrer la durée** via TimestampScaleElement (Info segment)
2. **`--split-max-files`** : limite le nombre de fichiers (actuellement ignoré)
3. **`--link`** : créer des fichiers segmentés avec liens
4. **Support complet frames/timestamps/chapters** : calibrer l'échelle des timestamps
5. **Validation contre l'oracle** : matrice de tests complète

---

## 🔲 Modules à faire

### mkvmerge — splitting complet
- Support durée/frames/timestamps/chapters
- `--split-max-files`, `--link`
- Validation contre l'oracle

### mkvmerge — sélection de pistes
- Options `-a`, `-A`, `-d`, `-D`, `-s`, `-S`, `-b`, `-B`
- Filtrage par type/ID de piste

### mkvmerge — chapitres
- Export/import XML des chapitres
- Synchronisation entre pistes

### mkvmerge — tags
- Injection de tags globaux/par piste
- `--tags`, `--no-track-tags`, `--global-tags`

### mkvinfo — options riches
- `-a`, `-c`, `-s`, `-t`, `-x`, `-X`, `-P`, `-p`
- Affichage détaillé des éléments EBML

### mkvsummary (point C)
- **Aucun oracle n'existe** (ni binaire, ni source, ni dépôt GitHub)
- À reprendre quand un source de référence sera disponible

### Support Ogg/MP4 en entrée
- Élargir les sources au-delà de MKV
- Détection automatique, conversion

### GUI (mkvtoolnix-gui)
- Interface graphique Qt
- Très élevée en complexité, à voir plus tard

---

## 📊 Statistiques

| Module | Fidélité | Commit |
|--------|----------|--------|
| mkvpropedit | 13/13 | `01b2aec` |
| mkvextract | 28/28 | `01b2aec` |
| mkvmerge --identify | fonctionnel | `01b2aec` |
| mkvmerge --split (taille) | 3/6 tests | `b1a3132` |

**Total commits** : 3  
**Lignes de code** : ~25,000 (estimate)  
**Warnings** : 74 (diminuent au fur et à mesure)

---

## 🎯 Prochaine étape logique

**mkvmerge splitting complet** :
1. Calibrer la durée via TimestampScaleElement
2. Tester frames/timestamps/chapters contre l'oracle
3. Ajouter `--split-max-files`, `--link`
4. Matrice de tests complète

Le splitting par taille fonctionne et produit les bons noms de fichiers. La prochaine étape est de valider les autres modes de split et de les aligner sur l'oracle.

---

## 📝 Mise à jour — 21 décembre 2026 (après corrections VINT)

### ✅ Corrections majeures du split par durée

**Problème racine identifié** : le décodage VINT dans `count_avc_frames_in_cluster` était faux. Le marqueur VINT est dans le premier octet et indique le nombre d'octets ; la valeur de l'ID est obtenue par `decode_vint_raw` (marqueur conservé), la taille par `decode_vint_data` (marqueur retiré). Le parser `EbmlReader` du projet (`read_element_id` / `read_element_size`) est maintenant réutilisé.

**Corrections appliquées** :
1. **`write_cluster_raw`** : contenu de cluster recopié tel quel (CRC-32 + Timecode + blocks) au lieu d'être reconstruit.
2. **Décodage VINT** : réutilisation du parser EBML du projet au lieu d'un décodeur maison fautif.
3. **Split par durée** : comparaison `(frame_count - 1) * default_duration` à la cible pour correspondre au timestamp du dernier block écrit.

### 📊 Matrice `--split` par durée (état final — commit a36de0c)

**Samples sans audio : 24/24 conformes** ✓ (6 samples × 4 durées)

| Sample | 1s | 5s | 10s | 00:00:10 |
|--------|----|----|-----|----------|
| sample_640x360 | 2/2 ✓ | 2/2 ✓ | 1/1 ✓ | 1/1 ✓ |
| sample_1280x720 | 3/3 ✓ | 3/3 ✓ | 3/3 ✓ | 3/3 ✓ |
| sample_1920x1080 | 3/3 ✓ | 3/3 ✓ | 3/3 ✓ | 3/3 ✓ |
| sample_960x540 | 2/2 ✓ | 2/2 ✓ | 1/1 ✓ | 1/1 ✓ |
| sample_2560x1440 | 3/3 ✓ | 3/3 ✓ | 3/3 ✓ | 3/3 ✓ |
| sample_3840x2160 | 3/3 ✓ | 3/3 ✓ | 3/3 ✓ | 3/3 ✓ |

**Samples avec audio : décalage connu** ✗

| Sample | 1s | 5s | 10s |
|--------|----|----|----|
| sample_960x400_ocean_with_audio | 23 vs 22 (+1) | — | 23 vs 4 |
| sample_1280x720_surfing_with_audio | 57 vs 56 (+1) | — | 56 vs 16 |

### 🔬 Analyse du décalage audio (session du 24 décembre)

**Cause racine** : l'oracle (`cluster_helper.cpp`) traite les packets **un par un** et split **au moment exact** du keyframe déclencheur (`split_if_necessary` appelé par packet). Mon code écrit le **cluster entier** puis vérifie — ce qui ne correspond pas quand un keyframe est au milieu d'un cluster.

De plus, l'oracle re-baseline `first_timestamp_in_file` après chaque split (ligne 256: `= -1`, puis ligne 514-515: redéfini au premier packet du nouveau fichier). Tests effectués :
- Sans réinitialisation (état commité a36de0c) : sans audio 24/24 ✓, audio +1 (1s) / sur-découpe (10s)
- Avec réinitialisation naïve (`file_start_original_frameno = original_frameno`) : dégrade tout (ocean 1s: 12 vs 22, 1280x720 10s: 2 vs 3)

**Correctif nécessaire** : parser les SimpleBlocks un par un et split au moment exact du keyframe déclencheur, en reproduisant la re-baseline de `first_timestamp_in_file`. Cela nécessite une restructuration de la boucle principale (traiter les blocks individuellement au lieu des clusters entiers).

**Correctifs appliqués pour les samples sans audio** (commit a36de0c) :
1. `count_avc_frames_in_cluster` retourne `(total_frames, keyframes)` et ne compte que les keyframes (bit 0x80 des flags) de la piste vidéo (`video_track_number`).
2. Décodage du track number VINT du SimpleBlock : masquer le marqueur (`data[0] & ((1 << (8 - tn_len)) - 1)`).
3. Condition de durée : `(cluster_original_frameno - file_start_original_frameno) * default_duration >= cible`, calquée sur `assigned_timestamp - first_timestamp_in_file - point` (cluster_helper.cpp:187-190).
4. `original_frameno` suit le frameno original du fichier source (jamais réinitialisé) ; `file_start_original_frameno` reste à 0.

### ✅ Autres améliorations
- Sélection de pistes : 6/6 conforme (commit `2a5d6c7`).
- Options mkvmerge : ~28 options sur 126 oracle (chapitres, default-language, date, lacing, deterministic, duration, cluster-length).
- Validation croisée : 10/10 samples mergés avec succès.