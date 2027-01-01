#!/usr/bin/env python3
import sys, zlib

def read_id(b, p):
    first = b[p]
    n = (first ^ 0x100).bit_length() - 7 if first else 1
    for n in range(1, 5):
        if first & (0x100 >> n):
            break
    return int.from_bytes(b[p:p+n], 'big'), p+n, n

def read_size(b, p):
    first = b[p]
    for n in range(1, 9):
        if first & (0x100 >> n):
            break
    v = int.from_bytes(b[p:p+n], 'big') & ((1 << (7*n)) - 1)
    return v, p+n

TOP = {0x1A45DFA3:'EBML',0x1853CA67:'Segment',0x114D9B74:'Info',0x1254C367:'Tags',
0x7446:'Tracks',0x1F43B675:'Cluster',0x1C53BB6B:'Cues',0x1043A770:'Chapters',
0x1FB3AB23:'Cluster?',0xEC:'Void',0xBF:'CRC32',0x4D80:'MuxingApp',0x5741:'WritingApp',
0x4489:'Duration',0x44BA:'TimecodeScale',0x73A4:'SegmentUID',0x44B8:'DateUTC',
0xE7:'Timecode',0xA3:'SimpleBlock',0xA0:'BlockGroup',0x33C4:'SeekHead',0x4D0:'Seek',
0x53AC:'SeekID',0x53AB:'SeekPosition',0x1654AE6B:'TrackEntry',0x86:'TrackNumber',
0x4DB:'TrackType',0x6E:'Enabled',0x54:'DefaultDuration',0x83:'TrackType2',0x22B59C:'Language'}

def dump(path, top_only=True):
    b = open(path,'rb').read()
    print(f"== {path} size={len(b)}")
    def walk(p, end, depth, in_cluster=False):
        while p < end:
            try: eid, q, idlen = read_id(b, p)
            except Exception: break
            if q >= len(b): break
            try: sz, r = read_size(b, q)
            except Exception: break
            if r + sz > end + 10: sz_d = end - r
            else: sz_d = sz
            name = TOP.get(eid, f"0x{eid:x}")
            extra = ""
            if eid == 0xE7 and r+sz_d <= 8: extra = f" ts={int.from_bytes(b[r:r+sz_d],'big')}"
            elif eid == 0x4489 and sz_d==8:
                import struct; extra = f" dur={struct.unpack('>d', b[r:r+8])[0]}"
            elif eid == 0x73A4: extra = f" uid={b[r:r+min(16,sz_d)].hex()}"
            elif eid == 0xBF: extra = f" crc={b[r:r+sz_d].hex()}"
            print("  "*depth + f"{name} @{p} size={sz_d}{extra}")
            if eid in (0x1A45DFA3,0x1853CA67,0x114D9B74,0x1254C367,0x7446,0x33C4,0x4D0,0x1C53BB6B,0xB2,0x137F23):
                walk(r, min(r+sz_d, len(b)), depth+1, in_cluster)
            elif eid == 0x1F43B675 and not top_only:
                walk(r, min(r+sz_d,len(b)), depth+1, True)
            elif eid == 0xA0 and not top_only:
                walk(r, min(r+sz_d,len(b)), depth+1, True)
            p = r + sz_d
    walk(0, len(b), 0)

for f in sys.argv[1:]:
    dump(f)
