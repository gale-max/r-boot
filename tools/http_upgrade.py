"""Local Recovery HTTP client. Explicit version rollback never uploads an old image."""
import argparse
from http.client import HTTPConnection
import json
from pathlib import Path


def request(port, path, body=None):
    conn=HTTPConnection("127.0.0.1",port,timeout=180)
    try:
        conn.request("GET" if path=="versions" else "POST","/"+path,body,
                     {"X-RBoot":"recovery","Content-Type":"application/octet-stream"})
        reply=conn.getresponse()
        data=reply.read().decode()
        if reply.status!=200:
            raise SystemExit(f"HTTP {reply.status} {data}")
        return json.loads(data) if path=="versions" else data
    finally:
        conn.close()


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port",type=int,default=8088)
    parser.add_argument("--firmware",action="store_true",help="select RBoot instead of Linux")
    sub=parser.add_subparsers(dest="cmd",required=True)
    sub.add_parser("versions")
    sub.add_parser("boot")
    sub.add_parser("cancel")
    sub.add_parser("confirm")
    sub.add_parser("upload").add_argument("file",type=Path)
    sub.add_parser("rollback").add_argument("version",type=int)
    a=parser.parse_args()
    body=None
    if a.cmd=="versions":
        print(json.dumps(request(a.port,"versions"),indent=2))
        return
    if a.cmd=="upload":
        path="upgrade" if a.firmware else "os/upgrade"
        if not 64<=a.file.stat().st_size<=((1 if a.firmware else 48)<<20):
            parser.error("FIT size out of range")
        body=a.file.read_bytes()
    elif a.cmd=="rollback":
        path="firmware/rollback" if a.firmware else "os/rollback"
        body=str(a.version)
    elif a.cmd=="boot":
        path="reset" if a.firmware else "os/boot"
    elif a.cmd=="cancel" and not a.firmware:
        path="os/cancel"
    elif a.cmd=="confirm" and a.firmware:
        path="confirm"
    else:
        parser.error("cancel applies to Linux, confirm applies to firmware")
    print(request(a.port,path,body))


if __name__=="__main__":
    main()
