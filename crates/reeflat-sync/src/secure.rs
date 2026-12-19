use std::{io, net::SocketAddr, time::Duration};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;
pub struct Secure(pub TcpListener, pub TlsAcceptor);
impl axum::serve::Listener for Secure {
    type Io = tokio_rustls::server::TlsStream<tokio::net::TcpStream>;
    type Addr = SocketAddr;
    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            if let Ok((stream, addr)) = self.0.accept().await
                && let Ok(Ok(tls)) =
                    tokio::time::timeout(Duration::from_secs(5), self.1.accept(stream)).await
            {
                return (tls, addr);
            }
        }
    }
    fn local_addr(&self) -> io::Result<Self::Addr> {
        self.0.local_addr()
    }
}
