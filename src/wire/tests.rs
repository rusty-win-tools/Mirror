use super::*;
use image::{ExtendedColorType, codecs::jpeg::JpegEncoder};
use std::sync::{Arc, mpsc};

fn synthetic() -> Vec<u8> {
    let rgb: Vec<u8> = (0..512 * 256)
        .flat_map(|i| {
            let (x, y) = (i % 512, i / 512);
            [
                ((x * 53) ^ (y * 77)) as u8,
                (x * 13 + y * 119) as u8,
                (x * y * 17) as u8,
            ]
        })
        .collect();
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, 90)
        .encode(&rgb, 512, 256, ExtendedColorType::Rgb8)
        .unwrap();
    jpeg
}

#[test]
fn only_explicit_local_ipv4_endpoints_are_allowed() {
    assert!(endpoint(" 192.168.1.4:54321 ").is_ok());
    assert!(endpoint("169.254.2.3:53100").is_ok());
    for bad in [
        "localhost:4000",
        "[::1]:81",
        "10.0.0.1:0",
        "0.0.0.0:20",
        "172.32.1.1:2",
        "8.8.8.8:443",
    ] {
        assert!(endpoint(bad).is_err(), "{bad}");
    }
}

#[test]
fn record_limits_and_jpeg_header_mismatch_are_rejected() {
    for mut bytes in [&[0, 0][..], &[0, 3, 1, 2], &[255, 255], &[0]] {
        assert!(read_record(&mut bytes, &mut [0; 32]).is_err());
    }
    let jpeg = synthetic();
    assert!(pixels::decode(&jpeg, [512, 257]).is_err());
    assert!(pixels::decode(&jpeg, [256, 256]).is_err());
    assert!(pixels::decode(b"not a JPEG", [2, 2]).is_err());
}

#[test]
fn loopback_requires_both_approvals_and_streams_an_encrypted_multirecord_image() -> Result<()> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let SocketAddr::V4(addr) = listener.local_addr()? else {
        unreachable!()
    };
    let (codes, shown) = mpsc::channel();
    let (ready, approved) = mpsc::channel();
    let sender = Arc::new(Control::default());
    let receiver = Arc::new(Control::default());
    let (control, tx) = (receiver.clone(), codes.clone());
    let server = thread::spawn(move || -> Result<Picture> {
        let (socket, _) = listener.accept()?;
        let mut channel = Channel::pair(socket, Role::Receive, &control, |code, _| {
            tx.send(code).unwrap();
        })?;
        assert!(channel.receive()?.is_none());
        channel.receive()?.context("Missing test frame")
    });
    let control = sender.clone();
    let client = thread::spawn(move || -> Result<usize> {
        let mut channel = Channel::pair(connect(addr)?, Role::Send, &control, |code, _| {
            codes.send(code).unwrap();
        })?;
        ready.send(())?;
        channel.heartbeat()?;
        let jpeg = synthetic();
        assert!(jpeg.len() > CHUNK);
        channel.send_frame([512, 256], &jpeg)?;
        Ok(jpeg.len())
    });
    let code = shown.recv_timeout(IO_TIMEOUT)?;
    assert_eq!(code, shown.recv_timeout(IO_TIMEOUT)?);
    assert_eq!(code.split_whitespace().count(), 6);
    sender.approve();
    assert_eq!(
        approved.recv_timeout(Duration::from_millis(200)),
        Err(mpsc::RecvTimeoutError::Timeout)
    );
    receiver.approve();
    approved.recv_timeout(IO_TIMEOUT)?;
    let frame = server.join().unwrap()?;
    assert_eq!(frame.image.size, [512, 256]);
    assert_eq!(frame.bytes, client.join().unwrap()?);
    Ok(())
}

#[test]
fn cancelling_an_invitation_or_pairing_never_returns_a_channel() -> Result<()> {
    let cancelled = Control::default();
    cancelled.stop();
    assert!(listen(Ipv4Addr::LOCALHOST, &cancelled, |_, _| {}).is_err());
    let (tx, rx) = mpsc::channel();
    let receiver = thread::spawn(move || -> Result<()> {
        let control = Control::default();
        let socket = listen(Ipv4Addr::LOCALHOST, &control, |addr, _| {
            tx.send(addr).unwrap()
        })?;
        assert!(Channel::pair(socket, Role::Receive, &control, |_, _| control.stop()).is_err());
        Ok(())
    });
    let client = TcpStream::connect(rx.recv_timeout(IO_TIMEOUT)?)?;
    let control = Control::default();
    assert!(Channel::pair(client, Role::Send, &control, |_, _| control.approve()).is_err());
    receiver.join().unwrap()
}
