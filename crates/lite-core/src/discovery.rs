// LANSyncBox Lite UDP 设备发现工具
// Copyright (c) 2026 Lisselde_E <Lisselde.E@outlook.com>.
// Licensed under the GNU General Public License v3.0.

use std::io::ErrorKind;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::time::Duration;

use crate::error::Result;
use crate::protocol::{DiscoveryPacket, DISCOVERY_PORT};

/// 绑定发现端口；同一台机器只运行一个 Lite 实例时使用固定端口。
pub fn bind(port: u16) -> Result<UdpSocket> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, port))?;
    socket.set_broadcast(true)?;
    Ok(socket)
}

pub fn bind_default() -> Result<UdpSocket> {
    bind(DISCOVERY_PORT)
}

pub fn send_to(socket: &UdpSocket, packet: &DiscoveryPacket, target: SocketAddr) -> Result<usize> {
    let bytes = packet.encode()?;
    Ok(socket.send_to(&bytes, target)?)
}

/// 向局域网广播发现包；同时向本机回环发送一次，便于同机测试。
pub fn broadcast(socket: &UdpSocket, packet: &DiscoveryPacket, port: u16) -> Result<()> {
    let bytes = packet.encode()?;
    for target in probe_targets(port) {
        let _ = socket.send_to(&bytes, target);
    }
    Ok(())
}

/// 获取本机局域网 IPv4 地址（优先非链路本地地址），找不到时回退 127.0.0.1。
pub fn local_ipv4() -> String {
    let mut fallback = None;
    if let Ok(interfaces) = if_addrs::get_if_addrs() {
        for iface in interfaces {
            if let if_addrs::IfAddr::V4(v4) = iface.addr {
                if v4.ip.is_loopback() || v4.ip.is_unspecified() {
                    continue;
                }
                if v4.ip.is_link_local() {
                    fallback.get_or_insert(v4.ip);
                    continue;
                }
                return v4.ip.to_string();
            }
        }
    }
    fallback
        .map(|ip| ip.to_string())
        .unwrap_or_else(|| "127.0.0.1".to_string())
}

/// 计算探测目标：受限广播 + 回环 + 每个本机 IPv4 接口的单播地址与子网定向广播。
///
/// Windows 上 255.255.255.255 往往只从默认路由网卡发出，多网卡/桥接/虚拟网卡场景会漏发；
/// 逐接口补发可避免目标端收不到探测包。
pub fn probe_targets(port: u16) -> Vec<SocketAddr> {
    let mut ips: Vec<Ipv4Addr> = vec![Ipv4Addr::BROADCAST, Ipv4Addr::LOCALHOST];
    if let Ok(interfaces) = if_addrs::get_if_addrs() {
        for iface in interfaces {
            if let if_addrs::IfAddr::V4(v4) = iface.addr {
                if v4.ip.is_loopback() || v4.ip.is_unspecified() {
                    continue;
                }
                ips.push(v4.ip);
                let broadcast = v4.broadcast.unwrap_or_else(|| {
                    let mask = u32::from(v4.netmask);
                    Ipv4Addr::from(u32::from(v4.ip) | !mask)
                });
                if !broadcast.is_unspecified() && !broadcast.is_broadcast() {
                    ips.push(broadcast);
                } else {
                    ips.push(Ipv4Addr::BROADCAST);
                }
            }
        }
    }
    ips.sort();
    ips.dedup();
    ips.into_iter()
        .map(|ip| SocketAddr::from((ip, port)))
        .collect()
}

/// 在超时内接收一个合法的 Lite 发现包；标准版包或损坏包会被忽略。
pub fn recv_timeout(
    socket: &UdpSocket,
    timeout: Duration,
) -> Result<Option<(DiscoveryPacket, SocketAddr)>> {
    socket.set_read_timeout(Some(timeout))?;
    let mut buf = [0u8; 4096];
    match socket.recv_from(&mut buf) {
        Ok((len, addr)) => match DiscoveryPacket::decode(&buf[..len]) {
            Ok(packet) => Ok(Some((packet, addr))),
            Err(_) => Ok(None),
        },
        Err(err)
            if matches!(
                err.kind(),
                ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::ConnectionReset
            ) =>
        {
            Ok(None)
        }
        Err(err) => Err(err.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet() -> DiscoveryPacket {
        DiscoveryPacket {
            device_id: "dev-1".into(),
            name: "测试设备".into(),
            tcp_port: 19527,
            fingerprint: "ab".repeat(32),
            pairing: true,
            probe: false,
        }
    }

    #[test]
    fn send_and_receive_on_loopback() {
        let server = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = server.local_addr().unwrap().port();
        let client = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let pkt = packet();
        send_to(&client, &pkt, SocketAddr::from((Ipv4Addr::LOCALHOST, port))).unwrap();
        let (received, _) = recv_timeout(&server, Duration::from_secs(1))
            .unwrap()
            .unwrap();
        assert_eq!(received, pkt);
    }

    #[test]
    fn ignores_non_lite_packets() {
        let server = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = server.local_addr().unwrap().port();
        let client = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        client
            .send_to(
                br#"{"room_code":"123456"}"#,
                SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
            )
            .unwrap();
        assert!(recv_timeout(&server, Duration::from_millis(100))
            .unwrap()
            .is_none());
    }
}
