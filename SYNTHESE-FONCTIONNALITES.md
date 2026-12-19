# Synthèse des fonctionnalités manquantes — mkvtoolnix-rs vs mkvtoolnix v104.0

## État actuel (ce qui fonctionne)

| Outil | Fonctionnalité | Statut |
|-------|---------------|--------|
| **mkvmerge** | Fusion de fichiers MKV (streaming, sans OOM) | ✅ Fonctionnel |
| **mkvmerge** | détection automatique des formats d'entrée | ⚠️ Basique (MKV uniquement) |
| **mkvinfo** | lecture/inspection des fichiers MKV | ✅ Fonctionnel |
| **mkvextract** | extraction vidéo AVC → Annex-B | ✅ Identique octet pour octet |
| **mkvextract** | extraction vidéo HEVC → Annex-B | ✅ ~identique (1 octet / 3 Go) |
| **mkvextract** | extraction audio Vorbis → Ogg | ✅ Fonctionnel (WAV identiques) |
| **mkvextract** | extraction sous-titres SRT → SRT | ✅ Identique octet pour octet |

## Fonctionnalités manquantes par priorité

### 🔴 Haute priorité (usage courant)

| Fonctionnalité | Description | Complexité |
|---------------|-------------|------------|
| **Extraction chapitres** | `mkvextract chapters out.xml` — export XML des chapitres | Moyenne |
| **Extraction tags** | `mkvextract tags out.xml` — export XML des tags globaux + par piste | Moyenne |
| **Extraction attachments** | `mkvextract attachments AID:out` — extraction des pièces jointes (polices, images) | Faible |
| **Extraction cues** | `mkvextract cues TID:out` — extraction des cues/index | Faible |
| **Extraction timestamps** | `mkvextract timestamps_v2 TID:out` — export des timestamps bruts | Faible |
| **mkvmerge : chapitres** | `--chapters <file>`, `--generate-chapters`, `--chapter-sync` | Moyenne |
| **mkvmerge : splitting** | `--split`, `--split-max-files`, `--link` — découpage en plusieurs fichiers | Élevée |
| **mkvmerge : sélection de pistes** | `-a`, `-A`, `-d`, `-D`, `-s`, `-S`, `-b`, `-B` — inclusion/exclusion par type | Faible |
| **mkvmerge : --identify / -J** | identification JSON des fichiers source | Faible |
| **mkvmerge : sync/delay** | `--sync`, `--delay` — adjustment des timestamps par piste | Moyenne |

### 🟡 Priorité moyenne (fonctionnalités avancées)

| Fonctionnalité | Description | Complexité |
|---------------|-------------|------------|
| **mkvmerge : tags** | `--tags`, `--no-track-tags`, `--global-tags`, `--no-global-tags` | Moyenne |
| **mkvmerge : track-order** | `--track-order` — contrôle de l'ordre des pistes dans le fichier de sortie | Faible |
| **mkvmerge : flags de pistes** | `--default-track`, `--forced-track`, `--track-enabled`, `--hearing-impaired`, etc. | Faible |
| **mkvmerge : --webm** | génération de fichiers WebM conformes | Moyenne |
| **mkvmerge : lacing** | `--disable-lacing`, `--enable-durations` | Moyenne |
| **mkvmerge : cluster-length** | `--cluster-length` — contrôle de la taille des clusters | Faible |
| **mkvmerge : attachments** | `--attach-file`, `--attachment-name`, `--attachment-mime-type` | Faible |
| **mkvextract : conversion charset** | `-c charset` — conversion des sous-titres texte | Moyenne |
| **mkvextract : --raw / --fullraw** | extraction brute sans conversion | Faible |
| **mkvextract : modes multiples** | plusieurs modes dans un seul appel (tracks + tags + chapters) | Faible |
| **mkvinfo : options riches** | `-a`, `-c`, `-s`, `-t`, `-x`, `-X`, `-P`, `-p` | Moyenne |

### 🟢 Basse priorité (cas rares / avancés)

| Fonctionnalité | Description | Complexité |
|---------------|-------------|------------|
| **mkvmerge : --append-mode** | contrôle du calcul des timestamps à l'append | Moyenne |
| **mkvmerge : --stop-after-video-ends** | arrêt après la fin de la vidéo principale | Faible |
| **mkvmerge : --reduce-to-core** | réduction des pistes audio HD à leur core | Élevée |
| **mkvmerge : --remove-dialog-normalization-gain** | suppression du gain de normalisation dialogue | Élevée |
| **mkvmerge : options vidéo avancées** | `--aspect-ratio`, `--display-dimensions`, `--crop-dimensions`, `--stereo-mode`, couleurs HDR | Élevée |
| **mkvmerge : --deterministic** | génération byte-identique avec seed | Moyenne |
| **mkvmerge : --engage** | fonctionnalités expérimentales | Variable |
| **mkvmerge : --priority** | priorité du processus | Faible |
| **Support Ogg/MP4 en entrée** | détection et lecture d'Ogg, MP4, etc. comme source | Élevée |
| **Support VobSub/PGS** | extraction de sous-titres graphiques (Blu-ray) | Élevée |
| **Support HDMV menus** | extraction/édition des menus Blu-ray | Très élevée |
| **GUI (mkvtoolnix-gui)** | interface graphique Qt | Très élevée |

## Estimation globale

- **~30% des fonctionnalités** du vrai mkvtoolnix sont implémentées (cœur : fusion, extraction vidéo/audio/subs).
- **~50% des fonctionnalités courantes** manquantes (chapitres, tags, attachments, splitting, sélection de pistes).
- **~20% des fonctionnalités avancées** manquantes (WebM, lacing, HDR, VobSub, HDMV, GUI).

## Recommandation d'ordre d'implémentation

1. **Extraction chapitres + tags** (XML) — indispensable pour la complétude
2. **Extraction attachments** — simple et utile
3. **mkvmerge : sélection de pistes** (`-a`, `-d`, `-s`) — très utilisé
4. **mkvmerge : --identify / -J** — utile pour le debugging
5. **mkvmerge : splitting** — nécessaire pour le BDRip
6. **mkvmerge : chapitres** (`--chapters`, `--generate-chapters`)
7. **mkvmerge : WebM** — conformité WebM
8. **Support Ogg/MP4 en entrée** — élargit les sources
9. **GUI** — très élevée en complexité, à voir plus tard