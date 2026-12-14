use super::*;

#[test]
fn requests_use_the_published_object_names() {
    use std::{
        io::{BufRead, BufReader, Write},
        net::{TcpListener, TcpStream},
    };

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let base = format!("http://{address}/distribution");
    let deadline = Deadline(Instant::now() + Duration::from_secs(10));
    let policy = TransportPolicy {
        allow_loopback_http: true,
        allow_dev_ca_bundle: false,
    };
    let origin = Origin::Url(Download::new(&base, deadline, policy).unwrap());
    let server = thread::spawn(move || {
        let mut paths = vec![];
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            let mut lines = BufReader::new(&stream).lines();
            let Some(line) = lines.next() else { break };
            paths.push(line.unwrap().split_whitespace().nth(1).unwrap().to_string());
            for header in lines {
                if header.unwrap().is_empty() {
                    break;
                }
            }
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\nConnection: close\r\n\r\nx")
                .unwrap();
        }
        paths
    });
    let commit = "a".repeat(40);
    let hash = "b".repeat(64);
    let fetched = (|| -> Result<()> {
        origin.head()?;
        origin.record(&release::commit_name(&commit)?)?;
        origin.optional_trust("timestamp.txt", 8)?;
        origin.optional_catalog_page(&hash, 8)?;
        origin.archive(&hash, Some(1))?;
        Ok(())
    })();
    // An empty connection releases the listener even if an earlier read failed.
    drop(TcpStream::connect(address).unwrap());
    let requests = server.join().unwrap();
    fetched.unwrap();
    assert_eq!(
        requests,
        [
            "/distribution/head.json".to_string(),
            format!("/distribution/commits/{commit}.json"),
            "/distribution/trust/timestamp.txt".to_string(),
            format!("/distribution/catalog/{hash}.txt"),
            format!("/distribution/{hash}.tar.gz"),
        ]
    );
}
