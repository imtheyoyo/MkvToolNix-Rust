# État d'avancement — 19 décembre 2026

## ✅ Terminé (identique au vrai mkvtoolnix v104.0)

### Extraction (mkvextract)
- **Vidéo AVC** : identique octet pour octet (7/7 samples)
- **Vidéo HEVC** : ~identique (1 octet / 3 Go)
- **Audio Vorbis (Ogg)** : WAV décodés identiques (conteneur Ogg diffère : serial aléatoire)
- **Sous-titres SRT** : **identique octet pour octet** 🎉

### Fusion (mkvmerge)
- Streaming sans OOM (3,68 Go testé)
- Détection automatique des pistes
- Conservation des métadonnées de base

### Inspection (mkvinfo)
- Lecture des pistes, duration, codec
- Concordance avec le vrai mkvinfo sur 9 samples

## 🔧 En cours (structure en place, implémentation incomplète)

### Modes d'extraction manquants
- **cues** : stub en place, IDs EBML à vérifier (0x1B538667 ?)
- **attachments** : stub en place, IDs EBML à vérifier (0x61A7, 0x61A5, 0x466E, 0x6532)
- **chapters** : stub (nécessite parsing XML complexe)
- **tags** : stub (nécessite parsing XML complexe)
- **timestamps_v2** : stub (format binaire)

### Options mkvmerge manquantes
- Sélection de pistes : `-a`, `-A`, `-d`, `-D`, `-s`, `-S`, `-b`, `-B`
- Identification : `--identify`, `-J`
- Chapitres : `--chapters`, `--generate-chapters`
- Splitting : `--split`, `--split-max-files`

## 📋 Prochaines étapes recommandées

1. **Vérifier les IDs EBML** pour cues/attachments/chapters/tags en utilisant le vrai mkvextract comme référence
2. **Implémenter cues** (format texte simple)
3. **Implémenter attachments** (extraction binaire)
4. **Ajouter --identify / -J** à mkvmerge (JSON)
5. **Ajouter sélection de pistes** à mkvmerge (-a/-d/-s)
6. **Implémenter chapters/tags** (XML, plus complexe)
7. **Splitting** (si nécessaire)

## 🎯 Recommandation

Les modes **cues** et **attachments** sont les plus simples à implémenter (format texte / binaire brut). Les modes **chapters** et **tags** nécessitent un parsing XML complet, ce qui est plus complexe.

Je recommande de commencer par **cues** et **attachments**, puis **--identify / -J**, puis la sélection de pistes. Les chapters/tags peuvent être faits en dernier car ils sont moins critiques pour un usage personnel.