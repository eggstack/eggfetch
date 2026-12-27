import asyncio, os, re, ssl, subprocess, sys
from pathlib import Path
import eggfetch
D=Path(os.environ["FIXTURE"])
def opts(ca):
    return dict(verify=str(ca), trust_env=False, timeout=eggfetch.Timeout(8,connect=1,total=8))
def h1(r):
    assert (r.status_code,r.http_version,r.text)==(200,"HTTP/1.1","origin"),(r.status_code,r.http_version,r.text)
def child(mode, base, proxy):
    o=opts(D/"ca.pem")
    if mode=="control":
        import socket, errno
        for family in (socket.AF_INET,socket.AF_INET6):
            try: socket.socket(family,socket.SOCK_DGRAM)
            except OSError as e: assert e.errno==errno.EACCES
            else: raise AssertionError("kernel filter did not deny UDP")
        return
    if mode=="strict":
        with eggfetch.Client(http3=True,**o) as c:
            try: c.get(base+"/strict")
            except eggfetch.EggfetchError as e: print("STRICT FAILED",type(e).__name__,str(e),flush=True)
            else: raise AssertionError("strict H3 accepted without UDP")
        return
    if mode=="proxy":
        o["proxy"]=proxy
    if mode=="cold":
        with eggfetch.Client(**o) as c: h1(c.get(base+"/cold"))
        return
    if mode in ("learned","proxy"):
        with eggfetch.Client(**o) as c:
            h1(c.get(base+"/"+mode+"-sync-cold"))
            h1(c.get(base+"/"+mode+"-sync-learned"))
        async def run():
            async with eggfetch.AsyncClient(**o) as c:
                h1(await c.get(base+"/"+mode+"-async-cold"))
                h1(await c.get(base+"/"+mode+"-async-learned"))
        asyncio.run(run())
        return
    raise AssertionError(mode)
async def main():
    tls=ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(D/"leaf.pem",D/"leaf.key")
    seen=[]; connects=[]
    async def origin(reader,writer):
        try:
            raw=await reader.readuntil(b"\r\n\r\n")
            method,path,v=raw.split(b"\r\n")[0].split()
            assert method==b"GET" and v==b"HTTP/1.1"
            seen.append(path.decode())
            port=writer.get_extra_info("sockname")[1]
            response=f'HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\nAlt-Svc: h3="127.0.0.1:{port}"; ma=60\r\n\r\norigin'.encode()
            writer.write(response);await writer.drain()
        finally:
            writer.close()
            await writer.wait_closed()
    tcp=await asyncio.start_server(origin,"127.0.0.1",0,ssl=tls)
    port=tcp.sockets[0].getsockname()[1]
    async def relay(r,w):
        try:
            while chunk:=await r.read(16384):
                w.write(chunk);await w.drain()
        finally:
            if w.can_write_eof(): w.write_eof()
    async def connect(reader,writer):
        upstream=None
        try:
            raw=await reader.readuntil(b"\r\n\r\n")
            method,target,ver=raw.split(b"\r\n")[0].split()
            assert method==b"CONNECT" and target==f"127.0.0.1:{port}".encode(),raw
            connects.append(target)
            other,upstream=await asyncio.open_connection("127.0.0.1",port)
            writer.write(b"HTTP/1.1 200 Connection Established\r\n\r\n");await writer.drain()
            tasks=[asyncio.create_task(relay(reader,upstream)),asyncio.create_task(relay(other,writer))]
            try:
                await asyncio.wait(tasks,return_when=asyncio.FIRST_COMPLETED)
            finally:
                for task in tasks: task.cancel()
                await asyncio.gather(*tasks,return_exceptions=True)
        finally:
            if upstream: upstream.close()
            writer.close()
    proxy=await asyncio.start_server(connect,"127.0.0.1",0)
    base=f"https://127.0.0.1:{port}"
    url=f"http://127.0.0.1:{proxy.sockets[0].getsockname()[1]}"
    try:
        for mode,expected in (("control",True),("cold",False),("learned",True),("proxy",False),("strict",True)):
            trace=D/(mode+".trace")
            cmd=["strace","-f","-e","trace=socket","-o",str(trace),str(D/"denyudp"),sys.executable,"-I",__file__,"child",mode,base,url]
            p=await asyncio.to_thread(subprocess.run,cmd,capture_output=True,text=True,timeout=40)
            print(mode,p.stdout,p.stderr,flush=True)
            assert p.returncode==0,(mode,p.returncode)
            udp=[s for s in trace.read_text().splitlines() if re.search(r"socket\(AF_INET6?, SOCK_DGRAM",s)]
            print(mode,"INET UDP syscalls",udp,flush=True)
            assert bool(udp)==expected,(mode,udp)
            assert all("EACCES" in s for s in udp),(mode,udp)
        assert seen==["/cold","/learned-sync-cold","/learned-sync-learned","/learned-async-cold","/learned-async-learned","/proxy-sync-cold","/proxy-sync-learned","/proxy-async-cold","/proxy-async-learned"],seen
        assert len(connects)==4,connects
        print("NETWORK NEUTRALITY PASS",seen,"CONNECT",len(connects),flush=True)
    finally:
        tcp.close();proxy.close();await tcp.wait_closed();await proxy.wait_closed()
if len(sys.argv)>1: child(*sys.argv[2:])
else: asyncio.run(main())
