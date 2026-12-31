// LANSyncBox Lite TLS 传输封装
// Copyright (c) 2026 Lisselde_E <Lisselde.E@outlook.com>.
// Licensed under the GNU General Public License v3.0.

// rustls 0.23.49 对 ring 默认提供者给出 PQ 迁移弃用提示；Lite 选用 ring 以降低 Windows 构建依赖。
#![allow(deprecated)]

use std::io::{Cursor, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Once};
use std::time::Duration;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{
    ClientConfig, ClientConnection, DigitallySignedStruct, ServerConfig, ServerConnection,
    SignatureScheme, StreamOwned,
};

use crate::error::{Error, Result};
use crate::identity::{fingerprint_hex, DeviceIdentity};
use crate::protocol::{decode_frame, encode_frame, WireMessage, MAX_FRAME_SIZE};

pub type ClientStream = StreamOwned<ClientConnection, TcpStream>;
pub type ServerStream = StreamOwned<ServerConnection, TcpStream>;

/// 握手完成后的连接空闲超时；配对向导期间用户浏览目录可能停顿较久，
/// 不能沿用握手阶段的几秒超时，否则服务端会提前断开连接。
const IDLE_TIMEOUT: Duration = Duration::from_secs(300);

fn ensure_crypto_provider() {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

/// 只信任指定 SHA-256 证书指纹的校验器（TOFU）。
#[derive(Debug)]
struct FingerprintVerifier {
    expected: String,
}

impl ServerCertVerifier for FingerprintVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        let actual = fingerprint_hex(end_entity.as_ref());
        if actual == self.expected {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General("证书指纹不匹配".into()))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &rustls::crypto::ring::default_provider().signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &rustls::crypto::ring::default_provider().signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

pub fn server_config(identity: &DeviceIdentity) -> Result<Arc<ServerConfig>> {
    ensure_crypto_provider();
    let mut cert_reader = Cursor::new(identity.cert_pem().as_bytes());
    let certs: Vec<CertificateDer<'static>> = rustls_pemfile::certs(&mut cert_reader)
        .collect::<std::result::Result<_, _>>()
        .map_err(|err| Error::Identity(format!("证书解析失败: {err}")))?;
    if certs.is_empty() {
        return Err(Error::Identity("证书为空".into()));
    }
    let mut key_reader = Cursor::new(identity.key_pem().as_bytes());
    let key = rustls_pemfile::private_key(&mut key_reader)
        .map_err(|err| Error::Identity(format!("私钥解析失败: {err}")))?
        .ok_or_else(|| Error::Identity("私钥为空".into()))?;
    let config = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|err| Error::Identity(format!("TLS 服务端配置失败: {err}")))?;
    Ok(Arc::new(config))
}

pub fn client_config(expected_fingerprint: &str) -> Result<Arc<ClientConfig>> {
    ensure_crypto_provider();
    let verifier = Arc::new(FingerprintVerifier {
        expected: expected_fingerprint.trim().to_ascii_lowercase(),
    });
    let config = ClientConfig::builder()
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    Ok(Arc::new(config))
}

/// 连接已配对设备并完成 TLS 握手；证书指纹必须与配对时保存的一致。
pub fn connect(
    addr: SocketAddr,
    expected_fingerprint: &str,
    timeout: Duration,
) -> Result<ClientStream> {
    let tcp = TcpStream::connect_timeout(&addr, timeout)?;
    tcp.set_read_timeout(Some(timeout))?;
    tcp.set_write_timeout(Some(timeout))?;
    tcp.set_nodelay(true)?;
    let server_name = ServerName::try_from("lansyncbox-lite")
        .map_err(|err| Error::Protocol(format!("服务器名称无效: {err}")))?;
    let conn = ClientConnection::new(client_config(expected_fingerprint)?, server_name)
        .map_err(|err| Error::Protocol(format!("TLS 客户端初始化失败: {err}")))?;
    let mut stream = StreamOwned::new(conn, tcp);
    stream
        .conn
        .complete_io(&mut stream.sock)
        .map_err(|err| Error::Protocol(format!("TLS 握手失败: {err}")))?;
    stream.sock.set_read_timeout(Some(IDLE_TIMEOUT))?;
    stream.sock.set_write_timeout(Some(IDLE_TIMEOUT))?;
    Ok(stream)
}

/// 在已接受的 TCP 连接上完成 TLS 服务端握手。
pub fn accept(
    tcp: TcpStream,
    identity: &DeviceIdentity,
    timeout: Duration,
) -> Result<ServerStream> {
    // 监听器可能处于非阻塞模式，accept 得到的流在 Windows 上会继承该状态
    tcp.set_nonblocking(false)?;
    tcp.set_read_timeout(Some(timeout))?;
    tcp.set_write_timeout(Some(timeout))?;
    tcp.set_nodelay(true)?;
    let conn = ServerConnection::new(server_config(identity)?)
        .map_err(|err| Error::Protocol(format!("TLS 服务端初始化失败: {err}")))?;
    let mut stream = StreamOwned::new(conn, tcp);
    stream
        .conn
        .complete_io(&mut stream.sock)
        .map_err(|err| Error::Protocol(format!("TLS 握手失败: {err}")))?;
    stream.sock.set_read_timeout(Some(IDLE_TIMEOUT))?;
    stream.sock.set_write_timeout(Some(IDLE_TIMEOUT))?;
    Ok(stream)
}

/// 在已绑定的监听器上等待一个连接并完成 TLS 握手。
pub fn accept_one(
    listener: &TcpListener,
    identity: &DeviceIdentity,
    timeout: Duration,
) -> Result<ServerStream> {
    let (tcp, _) = listener.accept()?;
    accept(tcp, identity, timeout)
}

pub fn write_frame<W: Write>(stream: &mut W, message: &WireMessage) -> Result<()> {
    let bytes = encode_frame(message)?;
    stream.write_all(&bytes)?;
    stream.flush()?;
    Ok(())
}

pub fn read_frame<R: Read>(stream: &mut R) -> Result<WireMessage> {
    let mut len_buf = [0u8; 4];
    stream.read_exact(&mut len_buf)?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len > MAX_FRAME_SIZE {
        return Err(Error::Protocol("帧长度超过上限".into()));
    }
    let mut payload = vec![0u8; len];
    stream.read_exact(&mut payload)?;
    let mut full = Vec::with_capacity(4 + len);
    full.extend_from_slice(&len_buf);
    full.extend_from_slice(&payload);
    let (message, _) = decode_frame(&full)?;
    Ok(message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;
    use std::thread;

    #[test]
    fn tls_roundtrip_and_fingerprint_check() {
        let server_id = DeviceIdentity::generate().unwrap();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = listener.local_addr().unwrap();

        let server_fp = server_id.fingerprint().to_string();
        let server = thread::spawn(move || {
            let mut stream = accept_one(&listener, &server_id, Duration::from_secs(3)).unwrap();
            let hello = read_frame(&mut stream).unwrap();
            hello.validate_hello().unwrap();
            write_frame(
                &mut stream,
                &WireMessage::hello_ack("server", "目标端", "fp", true, 19527),
            )
            .unwrap();
        });

        let mut client = connect(addr, &server_fp, Duration::from_secs(3)).unwrap();
        write_frame(
            &mut client,
            &WireMessage::hello("client", "连接端", "fp2", false, 0),
        )
        .unwrap();
        let ack = read_frame(&mut client).unwrap();
        ack.validate_hello().unwrap();
        server.join().unwrap();
    }

    #[test]
    fn rejects_wrong_fingerprint() {
        let server_id = DeviceIdentity::generate().unwrap();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let _ = accept_one(&listener, &server_id, Duration::from_millis(500));
        });
        let wrong = "00".repeat(32);
        assert!(connect(addr, &wrong, Duration::from_millis(500)).is_err());
        let _ = server.join();
    }
}
