#!/bin/bash
# Comparatif mkvmerge oracle vs mkvtoolnix-rs sur --split : nb fichiers + taille totale
ORACLE="/opt/data/cache/scratch/squashfs-root/usr/bin/mkvmerge"
export LD_LIBRARY_PATH="/opt/data/cache/scratch/squashfs-root/usr/lib"
MINE="/opt/data/projets/MkvToolNix/rust/target/release/mkvtoolnix-rs"
S="/opt/data/projets/MkvToolNix/samples"
W="/opt/data/cache/scratch/split_matrix"
rm -rf "$W"; mkdir -p "$W"

count_and_size() { # $1=dir
  local n=$(ls "$1" | grep -c '^out')
  local sz=$(cat "$1"/out* 2>/dev/null | wc -c)
  echo "$n ${sz}"
}

run_case() { # $1=sample $2=label $3=split-spec [extra args...]
  local sample="$1" label="$2" spec="$3"; shift 3
  local odir="$W/o_$label" mdir="$W/m_$label"
  rm -rf "$odir" "$mdir"; mkdir -p "$odir" "$mdir"
  (cd "$odir" && "$ORACLE" -o out.mkv --split "$spec" "$@" "$S/$sample" >/dev/null 2>&1)
  (cd "$mdir" && "$MINE" merge -o out.mkv --split "$spec" "$@" "$S/$sample" >/dev/null 2>&1)
  read on osz < <(count_and_size "$odir")
  read mn msz < <(count_and_size "$mdir")
  if [ "$on" = "$mn" ]; then v="OK "; else v="!! "; fi
  printf "%s %-38s oracle=%3s/%10s  mien=%3s/%10s\n" "$v" "$sample | $spec $*" "$on" "$osz" "$mn" "$msz"
}

for SAMP in sample_640x360.mkv sample_1280x720.mkv sample_1280x720_surfing_with_audio.mkv sample_960x400_ocean_with_audio.mkv; do
  run_case "$SAMP" "sz1k_$SAMP"      "1k"
  run_case "$SAMP" "sz100k_$SAMP"    "100k"
  run_case "$SAMP" "sz1M_$SAMP"      "1M"
  run_case "$SAMP" "d1s_$SAMP"       "1s"
  run_case "$SAMP" "d5s_$SAMP"       "5s"
  run_case "$SAMP" "d10s_$SAMP"      "10s"
  run_case "$SAMP" "frm200_$SAMP"    "frames:200"
  run_case "$SAMP" "ts5k10k_$SAMP"   "timestamps:5000,10000"
done
run_case sample_1280x720.mkv "dmax2_720" "5s" --split-max-files 2
