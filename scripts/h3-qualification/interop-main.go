package main
import (
 "bytes"
 "crypto/tls"
 "fmt"
 "io"
 "log"
 "net"
 "net/http"
 "os"
 "time"
 "github.com/quic-go/quic-go"
 "github.com/quic-go/quic-go/http3"
)
func main() {
 cert, err := tls.LoadX509KeyPair(os.Args[1], os.Args[2]); if err != nil { log.Fatal(err) }
 udp, err := net.ListenPacket("udp4","127.0.0.1:0"); if err != nil { log.Fatal(err) }
 tcp, err := net.Listen("tcp4","127.0.0.1:0"); if err != nil { log.Fatal(err) }
 up := udp.LocalAddr().(*net.UDPAddr).Port
 tp := tcp.Addr().(*net.TCPAddr).Port
 handler := http.HandlerFunc(func(w http.ResponseWriter,r *http.Request) {
  proto:=r.ProtoMajor
  if r.URL.Path=="/cold" {
   if proto!=1 || r.Method!="GET" { http.Error(w,"wrong transport",400);return }
   log.Printf("WIRE H1 GET /cold")
   w.Header().Set("Alt-Svc",fmt.Sprintf(`h3="127.0.0.1:%d"; ma=60`,up))
   io.WriteString(w,"cold");return
  }
  if proto!=3 { log.Printf("UNEXPECTED TCP %s %s",r.Method,r.URL.Path);http.Error(w,"wrong transport",400);return }
  switch r.URL.Path {
  case "/strict","/learned","/recovery":
   if r.Method!="GET" {http.Error(w,"wrong method",400);return}
   log.Printf("WIRE H3 GET %s",r.URL.Path);io.WriteString(w,r.URL.Path)
  case "/early","/early-data":
   if r.Method!="POST" {http.Error(w,"wrong method",400);return}
   log.Printf("WIRE H3 POST %s",r.URL.Path)
   w.WriteHeader(413);io.WriteString(w,"declined")
  case "/early-abort","/early-data-abort":
   if r.Method!="POST" {http.Error(w,"wrong method",400);return}
   log.Printf("WIRE H3 POST %s",r.URL.Path)
   panic("fixture intentionally aborts before response")
  case "/buffered","/upload":
   body,err:=io.ReadAll(io.LimitReader(r.Body,65537));if err!=nil {http.Error(w,"body",400);return}
   want:=byte(0x5a);if r.URL.Path=="/upload"{want=0x33}
   if r.Method!="POST" || !bytes.Equal(body,bytes.Repeat([]byte{want},32768)){http.Error(w,"wrong body",400);return}
   log.Printf("WIRE H3 POST %s bytes=%d",r.URL.Path,len(body));io.WriteString(w,"received")
  case "/stream":
   log.Printf("WIRE H3 GET /stream")
   w.Header().Set("Trailer","X-Interop-Trailer")
   for i:=0;i<64;i++ { if _,err:=w.Write(bytes.Repeat([]byte{byte(i)},32768));err!=nil{return};w.(http.Flusher).Flush();time.Sleep(2*time.Millisecond) }
   w.Header().Set("X-Interop-Trailer","complete")
   log.Print("STREAM COMPLETE")
  case "/cancel":
   log.Print("WIRE H3 GET /cancel")
   for i:=0;i<500;i++ {
    select {case <-r.Context().Done():log.Print("CANCEL OBSERVED");return;default:}
    if _,err:=w.Write(bytes.Repeat([]byte{0x43},32768));err!=nil { log.Print("CANCEL OBSERVED");return }
    w.(http.Flusher).Flush();time.Sleep(20*time.Millisecond)
   }
   log.Print("UNEXPECTED CANCEL COMPLETED")
  default:http.NotFound(w,r)
  }
 })
 tlsConf:=&tls.Config{Certificates:[]tls.Certificate{cert},MinVersion:tls.VersionTLS13,NextProtos:[]string{"http/1.1"}}
 h3:=&http3.Server{TLSConfig:tlsConf,QUICConfig:&quic.Config{Allow0RTT:false},Handler:handler}
 go func(){log.Fatal(h3.Serve(udp))}()
 go func(){log.Fatal((&http.Server{Handler:handler,TLSConfig:tlsConf}).Serve(tls.NewListener(tcp,tlsConf)))}()
 if err:=os.WriteFile(os.Args[3],[]byte(fmt.Sprintf("%d %d",tp,up)),0600);err!=nil{log.Fatal(err)}
 select{}
}
