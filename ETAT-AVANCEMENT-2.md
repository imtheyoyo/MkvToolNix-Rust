# État d'avancement — 19 décembre 2026 (suite)

## ✅ Corrections VINT / IDs EBML (cette session)

Le décodage VINT des IDs était correct ; le vrai problème était des **IDs EBML faux** dans ids.rs. Corrigés en vérifiant les octets réels dans les fichiers :
- **Cues** : ID réel = `0x1C53BB6B` (pas 0x1B538667)
- **Attachments** (maître) : ID réel = `0x1941A469` (pas 0x1F43B675)
- **AttachedFile** : ID réel = `0x61A7` (pas 0x61A5)
- **File_data** (contenu binaire d'un attachment) : ID réel = `0x465C` (pas 0x6532)

## ✅ Validé cette session

| Fonctionnalité | Résultat |
|---|---|
| **Extraction cues** | 57/57 timestamps identiques au vrai mkvextract |
| **Extraction attachments** | fonctionnel — contenu identique à la source (`/etc/hostname` extrait à l'identique) |
| **Extraction SRT** | identique octet pour octet (Street Fighter 3,68 Go) |
| **mkvmerge --identify / -J** | fonctionnel (texte + JSON) |
| **Sélection de pistes** (`-t`, `--delete`) | fonctionnel |
| Tests unitaires | 4/4 |

## ❌ Reste (non bloquant)

- **Cues** : `cluster_position`/`relative_position` décalés (sémantique d'offset fichier) ; timestamps parfaits.
- **Chapters/Tags** : stubs (parsing XML à faire).
- **mkvmerge** : splitting, chapitres, WebM, etc.