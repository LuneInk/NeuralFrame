use super::*;
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::timeout,
};

#[derive(Clone, Copy)]
enum Mode {
    Ranges,
    Whole,
    BadRange,
    Busy,
    Stall,
    Cut,
}

async fn serve(data: Arc<Vec<u8>>, mode: Mode) -> String {
    let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = socket.local_addr().unwrap();
    tokio::spawn(async move {
        let mut request_count = 0;
        while let Ok((mut stream, _)) = socket.accept().await {
            let data = data.clone();
            request_count += 1;
            tokio::spawn(async move {
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") && request.len() < 8192 {
                    let Ok(byte) = stream.read_u8().await else {
                        return;
                    };
                    request.push(byte);
                }
                let request = String::from_utf8_lossy(&request).to_lowercase();
                let range = request
                    .lines()
                    .find_map(|r| r.strip_prefix("range: bytes="));
                if matches!(mode, Mode::Stall) {
                    let _ = stream
                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 42\r\n\r\n0")
                        .await;
                    tokio::time::sleep(Duration::from_secs(10)).await;
                    return;
                }
                if matches!(mode, Mode::Busy) {
                    let _=stream.write_all(b"HTTP/1.1 503 Service Unavailable\r\nRetry-After: 11\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                    return;
                }
                let (status, bytes) = match range {
                    Some(range) if !matches!(mode, Mode::Whole) => {
                        let (lo, hi) = range.split_once('-').unwrap();
                        let lo = lo.parse::<usize>().unwrap();
                        let hi = hi.parse::<usize>().unwrap();
                        let offset = if matches!(mode, Mode::BadRange) {
                            lo + 1
                        } else {
                            lo
                        };
                        (
                            format!(
                                "206 Partial Content\r\nContent-Range: bytes {offset}-{hi}/{}",
                                data.len()
                            ),
                            &data[lo..=hi],
                        )
                    }
                    _ => ("200 OK".into(), data.as_slice()),
                };
                let header = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    bytes.len()
                );
                if stream.write_all(header.as_bytes()).await.is_err() {
                    return;
                }
                let chunk = if matches!(mode, Mode::Cut) && request_count == 1 {
                    &bytes[..bytes.len() / 2]
                } else {
                    bytes
                };
                let _ = stream.write_all(chunk).await;
            });
        }
    });
    format!("http://{address}/fixture")
}
async fn fixture(dir: &Path, data: Arc<Vec<u8>>, mode: Mode) -> Asset {
    Asset {
        size: data.len() as u64,
        sha256: format!("{:x}", Sha256::digest(&data[..])),
        url: serve(data, mode).await,
        cache_root: dir.into(),
        destination: dir.join("stage"),
    }
}
async fn receive(spec: Asset) -> Result<()> {
    let (_tx, rx) = watch::channel(false);
    timeout(Duration::from_secs(25), spec.receive(Arc::default(), rx))
        .await
        .unwrap()
}
#[tokio::test]
async fn whole_file_retry_limits_and_staging_ownership() {
    let root = tempfile::tempdir().unwrap();
    let data = Arc::new(vec![7u8; 8192]);
    let fail = fixture(root.path(), data.clone(), Mode::Busy).await;
    let err = receive(fail).await.unwrap_err();
    assert_eq!(
        (err.code, err.status, err.retry_after_ms),
        ("retryAfterExceeded", Some(503), Some(11000))
    );
    let mut mismatch = fixture(root.path(), data.clone(), Mode::Whole).await;
    mismatch.sha256 = "0".repeat(64);
    assert_eq!(
        receive(mismatch).await.unwrap_err().code,
        "componentChecksum"
    );
    assert!(!root.path().join("stage").exists());
    let cut = fixture(root.path(), data.clone(), Mode::Cut).await;
    receive(cut).await.unwrap();
    let repeat = fixture(root.path(), Arc::new(vec![4u8; 4096]), Mode::Whole).await;
    assert_eq!(receive(repeat).await.unwrap_err().code, "EEXIST");
    assert_eq!(fs::read(root.path().join("stage")).unwrap(), *data);
}
#[tokio::test]
async fn cancel_incomplete_body_removes_only_our_staging_file() {
    let root = tempfile::tempdir().unwrap();
    let spec = fixture(root.path(), Arc::new(vec![7; 42]), Mode::Stall).await;
    let (tx, rx) = watch::channel(false);
    let path = spec.destination.clone();
    let job = tokio::spawn(spec.receive(Arc::default(), rx));
    timeout(Duration::from_secs(5), async {
        while !path.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await
        }
    })
    .await
    .unwrap();
    tx.send_replace(true);
    assert_eq!(job.await.unwrap().unwrap_err().code, "aborted");
    assert!(!path.exists());
}
#[tokio::test]
async fn partial_ranges_resume_and_verify_before_return() {
    let bytes = Arc::new(
        (0..8 * MIB + 1234)
            .map(|x| (x % 251) as u8)
            .collect::<Vec<_>>(),
    );
    for mode in [Mode::BadRange, Mode::Ranges, Mode::Whole, Mode::Cut] {
        let root = tempfile::tempdir().unwrap();
        let spec = fixture(root.path(), bytes.clone(), mode).await;
        let target = spec.destination.clone();
        let expected = spec.sha256.clone();
        let dir = root.path().join("partial-downloads").join(&expected);
        fs::create_dir_all(&dir).unwrap();
        let external = root.path().join("other");
        fs::write(&external, "preserve").unwrap();
        fs::hard_link(&external, dir.join("1048576-3145727.part")).unwrap();
        if matches!(mode, Mode::Ranges) {
            fs::write(dir.join("0-1048575.part"), &bytes[..1048576]).unwrap();
            // A bad prefix from the previous process must trigger a full retry.
            fs::write(dir.join("3145728-5242879.part"), b"stale").unwrap();
        }
        let result = receive(spec).await;
        if matches!(mode, Mode::BadRange) {
            assert_eq!(result.unwrap_err().code, "invalidRange");
            assert!(!target.exists());
        } else {
            result.unwrap();
            assert_eq!(storage::sha256(&target).unwrap(), expected);
            assert!(!dir.exists());
        }
        assert_eq!(fs::read(external).unwrap(), b"preserve");
    }
}
#[test]
fn bounded_retry_after_and_redirect_origin() {
    assert_eq!(retry_after("1.5"), None);
    assert_eq!(retry_after(" 7 "), Some(7000));
    assert_eq!(retry_after("Wed, 21 Oct 2015 07:28:00 GMT"), Some(0));
    assert!(trusted_endpoint(
        &Url::parse("https://release-assets.githubusercontent.com/file").unwrap()
    ));
    assert!(!trusted_endpoint(
        &Url::parse("https://example.org/file").unwrap()
    ));
}
