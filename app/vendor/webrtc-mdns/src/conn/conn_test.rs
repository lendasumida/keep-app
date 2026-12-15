#[cfg(test)]
mod test {
    use std::sync::Arc;

    use tokio::time::timeout;

    use crate::config::Config;
    use crate::conn::*;

    async fn read_answer(raw: &[u8]) -> Option<IpAddr> {
        let socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let (tx, mut rx) = mpsc::channel(1);
        let queries = Arc::new(Mutex::new(vec![Query {
            name_with_suffix: "viewer.local.".to_owned(),
            query_result_chan: tx,
        }]));
        let mut parser = Parser::default();
        parser.start(raw).unwrap();
        run(
            &mut parser,
            &socket,
            &[],
            "192.0.2.1:5353".parse().unwrap(),
            DEFAULT_DEST_ADDR.parse().unwrap(),
            &queries,
        )
        .await;
        rx.try_recv().ok().map(|result| result.addr.ip())
    }

    fn address(name: &str, ip: [u8; 4]) -> Resource {
        Resource {
            header: ResourceHeader {
                typ: DnsType::A,
                class: DnsClass(0x8001),
                name: Name::new(name).unwrap(),
                ttl: RESPONSE_TTL,
                ..Default::default()
            },
            body: Some(Box::new(AResource { a: ip })),
        }
    }

    fn packet(answers: Vec<Resource>) -> Message {
        Message {
            header: Header {
                response: true,
                authoritative: true,
                ..Default::default()
            },
            answers,
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn keep_mdns_uses_the_announced_ip_on_a_different_interface() {
        let ip = [192, 0, 2, 99];
        let raw = packet(vec![address("viewer.local.", ip)]).pack().unwrap();
        assert_eq!(read_answer(&raw).await, Some(IpAddr::from(ip)));
    }

    #[tokio::test]
    async fn keep_mdns_can_find_aaaa_after_an_unrelated_record() {
        use crate::message::resource::aaaa::AaaaResource;
        let ip = "2001:db8::42".parse::<std::net::Ipv6Addr>().unwrap();
        let mut answer = address("viewer.local.", [0; 4]);
        answer.header.typ = DnsType::Aaaa;
        answer.body = Some(Box::new(AaaaResource { aaaa: ip.octets() }));
        let raw = packet(vec![address("other.local.", [192, 0, 2, 2]), answer])
            .pack()
            .unwrap();
        assert_eq!(read_answer(&raw).await, Some(IpAddr::V6(ip)));
    }

    #[tokio::test]
    async fn keep_mdns_does_not_substitute_the_packet_source_for_invalid_data() {
        let mut msg = packet(vec![address("viewer.local.", [192, 0, 2, 2])]);
        let raw = msg.pack().unwrap();
        assert_eq!(read_answer(&raw[..raw.len() - 1]).await, None);
        msg.answers[0].header.ttl = 0;
        assert_eq!(read_answer(&msg.pack().unwrap()).await, None);
        msg.answers[0].header.ttl = RESPONSE_TTL;
        msg.header.response = false;
        assert_eq!(read_answer(&msg.pack().unwrap()).await, None);
    }

    #[tokio::test]
    async fn test_multiple_close() -> Result<()> {
        let server_a = DnsConn::server(
            SocketAddr::new(Ipv4Addr::new(0, 0, 0, 0).into(), 5353),
            Config::default(),
        )?;

        server_a.close().await?;

        if let Err(err) = server_a.close().await {
            assert_eq!(err, Error::ErrConnectionClosed);
        } else {
            panic!("expected error, but got ok");
        }

        Ok(())
    }

    #[tokio::test]
    async fn test_close_releases_socket_while_conn_is_retained() -> Result<()> {
        let server = DnsConn::server(
            SocketAddr::new(Ipv4Addr::new(0, 0, 0, 0).into(), 0),
            Config::default(),
        )?;

        let socket = server.socket_weak_for_test().await;

        server.close().await?;

        assert!(
            socket.upgrade().is_none(),
            "close returned while the UDP socket was still retained"
        );

        Ok(())
    }

    #[tokio::test]
    async fn test_close_stops_pending_queries() -> Result<()> {
        let server = Arc::new(DnsConn::server(
            SocketAddr::new(Ipv4Addr::new(0, 0, 0, 0).into(), 0),
            Config::default(),
        )?);
        let query_task = tokio::spawn({
            let server = Arc::clone(&server);
            async move {
                let (_close_query_tx, close_query_rx) = mpsc::channel(1);
                server.query("unresolvable.local", close_query_rx).await
            }
        });

        tokio::task::yield_now().await;
        server.close().await?;

        let query_result = timeout(Duration::from_millis(100), query_task)
            .await
            .expect("pending mDNS query did not stop when the connection closed")
            .expect("pending mDNS query task panicked");
        assert_eq!(query_result, Err(Error::ErrConnectionClosed));

        Ok(())
    }

    #[tokio::test]
    async fn test_query_respect_timeout() -> Result<()> {
        let server_a = DnsConn::server(
            SocketAddr::new(Ipv4Addr::new(0, 0, 0, 0).into(), 5353),
            Config::default(),
        )?;

        let (a, b) = mpsc::channel(1);

        timeout(Duration::from_millis(100), a.send(()))
            .await
            .unwrap()
            .unwrap();

        let res = server_a.query("invalid-host", b).await;
        assert!(res.is_err(), "server_a.query expects timeout!");

        server_a.close().await?;

        Ok(())
    }
}
