#!/usr/bin/env python3
"""Sonde les clusters d'un MKV : taille, timecode, blocs (piste, keyframe, taille payload, ts rel).
Usage: probe_clusters.py file.mkv > json"""
import sys, json

def read_id(b, p):
    first = b[p]
    for n in range(1, 5):
        if first & (0x100 >> n):
            return int.from_bytes(b[p:p+n], 'big'), p+n
    raise ValueError

def read_size(b, p):
    first = b[p]
    for n in range(1, 9):
        if first & (0x100 >> n):
            v = int.from_bytes(b[p:p+n], 'big') & ((1 << (7*n)) - 1)
            return v, p+n
    raise ValueError

CLUSTER=0x1F43B675; TIMECODE=0xE7; SIMPLE=0xA3; BLOCKGROUP=0xA0; BLOCK=0xA1
SEGMENT=0x1853CA67

def probe(path):
    b = open(path,'rb').read()
    _, p = read_id(b, 0); sz, p = read_size(b, p)  # EBML
    p += sz
    eid, q = read_id(b, p); ssz, r = read_size(b, q)  # Segment
    clusters = []
    end = r + ssz if ssz != (1<<56)-1 else len(b)
    while r < end:
        try: eid, q = read_id(b, r)
        except: break
        ssz, s = read_size(b, q)
        if eid == CLUSTER:
            cpos, cend = r, s + ssz
            tc = None; blocks = []
            k = s
            while k < cend:
                bid, bq = read_id(b, k); bsz, bs = read_size(b, bq)
                if bid == TIMECODE:
                    tc = int.from_bytes(b[bs:bs+bsz], 'big')
                elif bid in (SIMPLE, BLOCK):
                    n = (b[bs] ^ 0x100).bit_length() - 7 if b[bs] else 1
                    for n2 in range(1,8):
                        if b[bs] & (0x100 >> n2): n = n2; break
                    tn = int.from_bytes(b[bs:bs+n], 'big') & ((1<<(7*n))-1)
                    flags = b[bs+n+2]
                    lace = flags & 0x06
                    nframes = 1
                    if lace == 1: nframes = b[bs+n+3] + 1
                    elif lace == 2:
                        if b[bs+n+3] < 255: nframes = 2
                        else:
                            # xiph lacing vint
                            q2 = bs+n+3; ff = b[q2]
                            for n3 in range(1,9):
                                if ff & (0x100>>n3): nframes = int.from_bytes(b[q2:q2+n3],'big') & ((1<<(7*n3))-1); break
                    elif lace == 4:
                        q2 = bs+n+3; ff = b[q2]
                        for n3 in range(1,9):
                            if ff & (0x100>>n3): nframes = 1 + (int.from_bytes(b[q2:q2+n3],'big') & ((1<<(7*n3))-1)); break
                    payload = bsz - (n + 3 + (1 if lace==1 else (1 if lace==2 and b[bs+n+3]<255 else 0)))
                    blocks.append(dict(track=tn, key=bool(flags&0x80), size=payload,
                                       rel=int.from_bytes(b[bs+n:bs+n+2],'big'),
                                       block_bytes=bsz+n+3-bsz, total=bq-s+bsz+ (q-bs) if False else (bs+bsz)-k,
                                       frames=nframes, kind='simple' if bid==SIMPLE else 'group'))
                elif bid == BLOCKGROUP:
                    blocks.append(dict(track=None, key=True, size=bsz, rel=None, frames=1, kind='group', total=(bs+bsz)-k))
                k = bs + bsz
            clusters.append(dict(pos=cpos, total=cend-cpos, tc=tc, blocks=blocks))
            r = cend
        else:
            r = s + ssz
    return clusters

if __name__ == '__main__':
    print(json.dumps(probe(sys.argv[1])))
