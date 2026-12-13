"""Create dedicated inverted NOR/NAND media for the QEMU SPI bus."""
import argparse
from pathlib import Path
def make(path,nand,seed=b""):
    cap=(128 if nand else 8)<<20
    if len(seed)>cap:raise ValueError("image too large")
    with path.open("xb") as f:
        f.write(b"RBSPI001"+bytes([nand]))
        f.truncate(512+cap//2048*2560)
        table=bytes(range(255,-1,-1))
        for i in range(0,len(seed),2048):
            f.seek(512+(i//2048)*2560)
            f.write(seed[i:i+2048].translate(table))
if __name__=="__main__":
    p=argparse.ArgumentParser()
    p.add_argument("kind",choices=("nor","nand"))
    p.add_argument("file",type=Path)
    p.add_argument("--seed",type=Path)
    a=p.parse_args()
    make(a.file,a.kind=="nand",a.seed.read_bytes() if a.seed else b"")
