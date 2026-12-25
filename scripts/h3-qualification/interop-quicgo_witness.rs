#![cfg(feature="http3")]
use eggfetch_core::{Client,HttpVersionPolicy,TlsConfig,RequestBody};
use bytes::Bytes;
use futures_util::{StreamExt,stream};
use std::time::Duration;

#[tokio::test(flavor="multi_thread")]
async fn independent_quicgo_wire() {
 let ca=std::env::var("INTEROP_CA").expect("fixture CA");
 let tcp=std::env::var("INTEROP_TCP").expect("fixture TCP");
 let udp=std::env::var("INTEROP_UDP").expect("fixture UDP");
 let tls=|| TlsConfig::builder().additional_ca_certificate_path(&ca).unwrap().build();
 let strict=Client::builder().tls_config(tls()).http_version_policy(HttpVersionPolicy::Http3Only).build();
 let auto=Client::builder().tls_config(tls()).http_version_policy(HttpVersionPolicy::Http1Only).http3_discovery(true).build();
 let u=|port:&str,path:&str|format!("https://localhost:{port}{path}");
 let mut r=strict.get(&u(&udp,"/strict")).unwrap().send().await.unwrap();
 assert_eq!(r.version(),http::Version::HTTP_3);assert_eq!(r.text().await.unwrap(),"/strict");
 let mut r=auto.get(&u(&tcp,"/cold")).unwrap().send().await.unwrap();
 assert_eq!(r.version(),http::Version::HTTP_11);assert_eq!(r.text().await.unwrap(),"cold");
 let mut r=auto.get(&u(&tcp,"/learned")).unwrap().send().await.unwrap();
 assert_eq!(r.version(),http::Version::HTTP_3);assert_eq!(r.text().await.unwrap(),"/learned");
 let mut r=auto.post(&u(&tcp,"/buffered")).unwrap().body(vec![0x5a;32768]).send().await.unwrap();
 assert_eq!(r.version(),http::Version::HTTP_3);assert_eq!(r.text().await.unwrap(),"received");
 let body=RequestBody::from_stream(stream::iter((0..32).map(|_|Ok(Bytes::from(vec![0x33;1024])))),Some(32768));
 let mut r=strict.post(&u(&udp,"/upload")).unwrap().body(body).send().await.unwrap();
 assert_eq!(r.version(),http::Version::HTTP_3);assert_eq!(r.text().await.unwrap(),"received");
 // Delay request-body EOF until after the peer has had time to send its
 // complete early response and STOP_SENDING. The producer emits no DATA.
 let delayed_empty=|| RequestBody::from_stream(stream::once(async {
     tokio::time::sleep(Duration::from_millis(700)).await;
 }).filter_map(|()| async {None::<Result<Bytes,eggfetch_core::Error>>}),None);
 let mut r=strict.post(&u(&udp,"/early")).unwrap().body(delayed_empty()).send().await.unwrap();
 assert_eq!(r.version(),http::Version::HTTP_3);assert_eq!(r.status().as_u16(),413);
 assert_eq!(r.text().await.unwrap(),"declined");
 let err=strict.post(&u(&udp,"/early-abort")).unwrap().body(delayed_empty()).send().await.expect_err("peer abort without response must fail");
 assert!(format!("{err:?}").contains("H3_INTERNAL_ERROR"),"{err:?}");
 let mut r=auto.get(&u(&tcp,"/stream")).unwrap().send().await.unwrap();
 assert_eq!(r.version(),http::Version::HTTP_3);
 assert!(r.trailers().is_none());
 let mut s=r.bytes_stream().unwrap();let mut offset=0usize;
 while let Some(chunk)=s.next().await {for b in chunk.unwrap(){assert_eq!(b,(offset/32768) as u8);offset+=1;}}
 drop(s);assert_eq!(offset,2097152);
 assert_eq!(r.trailers().expect("trailers after drain").get("x-interop-trailer").unwrap(),"complete");
 let mut r=auto.get(&u(&tcp,"/cancel")).unwrap().send().await.unwrap();
 assert_eq!(r.version(),http::Version::HTTP_3);
 let mut s=r.bytes_stream().unwrap();
 assert!(!tokio::time::timeout(Duration::from_secs(3),s.next()).await.unwrap().unwrap().unwrap().is_empty());
 drop(s);drop(r);
 let mut r=tokio::time::timeout(Duration::from_secs(5),auto.get(&u(&tcp,"/recovery")).unwrap().send()).await.unwrap().unwrap();
 assert_eq!(r.version(),http::Version::HTTP_3);assert_eq!(r.text().await.unwrap(),"/recovery");
 // The peer rejects before the delayed first nonempty DATA chunk. The
 // second poll would panic: an accepted request-side stop must drop the
 // producer rather than continue reading it or attempt to replay it.
 let delayed_data=|| RequestBody::from_stream(stream::once(async {
     tokio::time::sleep(Duration::from_millis(700)).await;
     Ok(Bytes::from_static(b"delayed nonempty payload"))
 }).chain(stream::once(async { panic!("producer polled after STOP_SENDING") })),None);
 let mut r=auto.post(&u(&tcp,"/early-data")).unwrap().body(delayed_data()).send().await.unwrap();
 assert_eq!(r.version(),http::Version::HTTP_3);assert_eq!(r.status().as_u16(),413);
 assert_eq!(r.text().await.unwrap(),"declined");
 let err=auto.post(&u(&tcp,"/early-data-abort")).unwrap().body(delayed_data()).send().await.expect_err("non-NO_ERROR stop must fail without fallback");
 assert!(format!("{err:?}").contains("H3_INTERNAL_ERROR"),"{err:?}");
}
