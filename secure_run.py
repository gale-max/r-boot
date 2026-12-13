"""Run signed samples with the public key embedded in the secure profile."""
from run import TARGET,machine,command

def launch():
    board=command(TARGET)
    board=board[:board.index("-device")]+["-nic","none"]
    board[board.index("-bios")+1]="target/rboot-secure.bin"
    for name,addr in [("signed.efi","4b000000"),("secure-linux.itb","48000000")]:
        board+=["-device",f"loader,file=target/{name},addr=0x{addr},force-raw=on"]
    with machine(board) as r:
        print(r(),end="")
        for cmd,expected in [
            ("secureboot status","enforced"),
            ("bootefi 4b000000 %x"%(TARGET/"signed.efi").stat().st_size,"rboot efi relocated ok"),
            ("bootm 48000000 %x"%(TARGET/"secure-linux.itb").stat().st_size,"RBOOT_USERSPACE_OK")
        ]:
            out=r(cmd,b"RBOOT_USERSPACE_OK",timeout=85)
            if expected not in out:raise RuntimeError(out[-350:])
            print("PASS",cmd,expected)
if __name__=="__main__":launch()
