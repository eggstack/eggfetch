print('PYTHON STARTED',flush=True)
import asyncio, ssl, os, re, errno, socket
print('STDLIB IMPORTED',flush=True)
for kind in (socket.SOCK_DGRAM, socket.SOCK_STREAM):
    try: socket.socket(socket.AF_INET,kind)
    except OSError as exc: assert exc.errno==errno.EACCES
    else: raise AssertionError('IPv4 socket not denied')
print('KERNEL IPV4 SOCKET CONTROL EACCES',flush=True)
from pathlib import Path
import eggfetch
print('EGGFETCH IMPORTED',flush=True)
from aioquic.asyncio import serve, QuicConnectionProtocol
from aioquic.h3.connection import H3Connection,H3_ALPN
from aioquic.h3.events import HeadersReceived
from aioquic.quic.configuration import QuicConfiguration
from aioquic.quic.events import ProtocolNegotiated, HandshakeCompleted, ConnectionTerminated
print('AIOQUIC IMPORTED',flush=True)
D=Path(os.environ["FIXTURE"])
h3_seen=[];tcp_seen=[]
class Peer(QuicConnectionProtocol):
    h3=None
    def quic_event_received(self,event):
        if isinstance(event,(ProtocolNegotiated,HandshakeCompleted,ConnectionTerminated)):
            print('V6 PEER',type(event).__name__,repr(event),flush=True)
        if isinstance(event,ProtocolNegotiated):
            assert event.alpn_protocol=="h3"
            self.h3=H3Connection(self._quic)
        if self.h3:
            for e in self.h3.handle_event(event):
                if isinstance(e,HeadersReceived):
                    h=dict(e.headers)
                    assert h[b":method"]==b"GET"
                    h3_seen.append(h[b":path"])
                    self.h3.send_headers(e.stream_id,[(b":status",b"200"),(b"content-length",b"2")])
                    self.h3.send_data(e.stream_id,b"h3",end_stream=True);self.transmit()
async def main():
    conf=QuicConfiguration(is_client=False,alpn_protocols=H3_ALPN)
    conf.load_cert_chain(str(D/"leaf.pem"),str(D/"leaf.key"))
    peer=await serve("::1",0,configuration=conf,create_protocol=Peer)
    port=peer._transport.get_extra_info("sockname")[1]
    tls=ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER);tls.load_cert_chain(D/"leaf.pem",D/"leaf.key")
    async def origin(r,w):
        try:
            raw=await r.readuntil(b"\r\n\r\n")
            method,path,v=raw.split(b"\r\n")[0].split(); assert method==b"GET" and v==b"HTTP/1.1"
            tcp_seen.append(path)
            w.write(f'HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\nAlt-Svc: h3="[::1]:{port}"; ma=60\r\n\r\nh1'.encode());await w.drain()
        finally:
            w.close();await w.wait_closed()
    tcp=await asyncio.start_server(origin,"::1",0,ssl=tls)
    base=f"https://[::1]:{tcp.sockets[0].getsockname()[1]}"
    badconf=QuicConfiguration(is_client=False,alpn_protocols=H3_ALPN)
    badconf.load_cert_chain(str(D/"wrong.pem"),str(D/"wrong.key"))
    badpeer=await serve("::1",0,configuration=badconf,create_protocol=Peer)
    badport=badpeer._transport.get_extra_info("sockname")[1]
    try:
        async with eggfetch.AsyncClient(http3=True,verify=str(D/"ca.pem"),trust_env=False,timeout=8) as c:
            r=await c.get(f"https://[::1]:{port}/strict");print("V6 STRICT",r.http_version,r.text,flush=True);assert (r.http_version,r.text)==("HTTP/3","h3")
            try:
                await c.get(f"https://[::1]:{badport}/wrong-san")
            except eggfetch.EggfetchError as e:
                print("V6 WRONG SAN",type(e).__name__,str(e),flush=True)
                assert re.search(r'not[ _-]?valid[ _-]?for[ _-]?name|does not match|certificate.*(?:hostname|name mismatch)|notvalidforname',str(e),re.I),str(e)
            else: raise AssertionError("IPv6 origin accepted DNS-only leaf")
        async with eggfetch.AsyncClient(verify=str(D/"ca.pem"),trust_env=False,timeout=8) as c:
            r=await c.get(base+"/cold");print("V6 COLD",r.http_version,r.text,r.headers,flush=True);assert (r.http_version,r.text)==("HTTP/1.1","h1")
            r=await c.get(base+"/learned");print("V6 LEARNED",r.http_version,r.text,tcp_seen,h3_seen,flush=True);assert (r.http_version,r.text)==("HTTP/3","h3")
        assert tcp_seen==[b"/cold"] and h3_seen==[b"/strict",b"/learned"],(tcp_seen,h3_seen)
        print("V6 WIRE PASS",tcp_seen,h3_seen,flush=True)
    finally:
        tcp.close();await tcp.wait_closed();peer.close();badpeer.close()
asyncio.run(main())
