use std::{
    fs::File,
    io::{self, Read, Write},
    net::{TcpStream, ToSocketAddrs},
    path::Path,
    time::Duration,
};

use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD_NO_PAD, Engine};
use ssh2::{HashType, MethodType, Session};

use crate::SshSettings;

const VERSION: u8 = 2;
const INIT: u8 = 1;
const OPEN: u8 = 3;
const CLOSE: u8 = 4;
const READ: u8 = 5;
const WRITE: u8 = 6;
const LSTAT: u8 = 7;
const REMOVE: u8 = 13;
const MKDIR: u8 = 14;
const RMDIR: u8 = 15;
const RENAME: u8 = 18;
const STATUS: u8 = 101;
const HANDLE: u8 = 102;
const DATA: u8 = 103;
const ATTRS: u8 = 105;
const EXTENDED: u8 = 200;

const NO_SUCH_FILE: u32 = 2;
const POSIX_RENAME: &[u8] = b"posix-rename@openssh.com";
const BLOCK: usize = 64 * 1024;
const PIPELINE: usize = 8;

pub trait Transport: Read + Write {}
impl<T: Read + Write> Transport for T {}

struct SshChannel(ssh2::Channel);

impl Read for SshChannel {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.0.read(buffer)
    }
}

impl Write for SshChannel {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        // Blocking writes already send data. The SSH channel's flush drops incoming replies.
        Ok(())
    }
}

pub struct Sftp {
    transport: Box<dyn Transport>,
    next_id: u32,
    posix_rename: bool,
}

#[derive(Debug)]
pub struct Stat {
    pub len: Option<u64>,
    permissions: u32,
}

impl Stat {
    pub fn is_dir(&self) -> bool { self.permissions & 0o170000 == 0o040000 }
    pub fn is_file(&self) -> bool { self.permissions & 0o170000 == 0o100000 }
}

impl Sftp {
    pub fn connect(settings: &SshSettings) -> Result<Self> {
        settings.validate()?;
        let session = handshake(&settings.host, settings.port)?;
        ensure!(host_fingerprint(&session)? == settings.fingerprint,
            "Host key does not match. Verify the SSH fingerprint on the hosting machine before trying again");
        session.userauth_pubkey_file(&settings.user, None, Path::new(&settings.key_path), None)
            .context("SSH key was rejected. Verify the dedicated account, key file, and authorized_keys")?;
        ensure!(session.authenticated(), "The SFTP account did not authenticate");
        let mut channel = session.channel_session()?;
        channel.subsystem("sftp").context("Start the SFTP subsystem")?;
        Self::start(Box::new(SshChannel(channel)))
    }

    pub fn start(transport: Box<dyn Transport>) -> Result<Self> {
        let mut client = Self { transport, next_id: 0, posix_rename: false };
        let mut init = vec![INIT];
        put_u32(&mut init, 3);
        client.send(&init)?;
        let reply = client.receive()?;
        let mut data = Packet(&reply);
        ensure!(data.byte()? == VERSION && data.u32()? == 3, "The host must support SFTP version 3");
        while !data.0.is_empty() {
            let name = data.bytes()?;
            let version = data.bytes()?;
            if name == POSIX_RENAME && version == b"1" {
                client.posix_rename = true;
            }
        }
        Ok(client)
    }

    pub fn require_posix_rename(&self) -> Result<()> {
        ensure!(self.posix_rename, "The host must support OpenSSH posix-rename@openssh.com to update a published item");
        Ok(())
    }

    pub fn lstat(&mut self, path: &str) -> Result<Option<Stat>> {
        let mut fields = Vec::new();
        put_bytes(&mut fields, path.as_bytes());
        let reply = self.call(LSTAT, &fields)?;
        let mut data = Packet(&reply);
        if data.byte()? == STATUS {
            let code = data.u32()?;
            if code == NO_SUCH_FILE {
                return Ok(None);
            }
            return Err(status_error(code, &mut data)).with_context(|| format!("Check {path}"));
        }
        ensure!(reply[0] == ATTRS, "Unexpected SFTP attributes reply");
        let flags = data.u32()?;
        let len = if flags & 1 != 0 { Some(data.u64()?) } else { None };
        if flags & 2 != 0 {
            data.u32()?;
            data.u32()?;
        }
        let permissions = if flags & 4 != 0 { data.u32()? } else { 0 };
        Ok(Some(Stat { len, permissions }))
    }

    pub fn mkdir(&mut self, path: &str) -> Result<()> {
        let mut fields = Vec::new();
        put_bytes(&mut fields, path.as_bytes());
        put_u32(&mut fields, 4);
        put_u32(&mut fields, 0o750);
        self.expect_status(MKDIR, &fields).with_context(|| format!("Create {path}"))
    }

    pub fn remove(&mut self, path: &str) -> Result<()> {
        self.one_path(REMOVE, path).with_context(|| format!("Remove {path}"))
    }

    pub fn rmdir(&mut self, path: &str) -> Result<()> {
        self.one_path(RMDIR, path).with_context(|| format!("Remove directory {path}"))
    }

    pub fn rename(&mut self, from: &str, to: &str, replace: bool) -> Result<()> {
        let mut fields = Vec::new();
        let opcode = if replace {
            self.require_posix_rename()?;
            put_bytes(&mut fields, POSIX_RENAME);
            EXTENDED
        } else {
            RENAME
        };
        put_bytes(&mut fields, from.as_bytes());
        put_bytes(&mut fields, to.as_bytes());
        self.expect_status(opcode, &fields).with_context(|| format!("Commit {to}"))
    }

    pub fn read_small(&mut self, path: &str, length: u64) -> Result<Vec<u8>> {
        ensure!(length <= wisp_common::MAX_MANIFEST, "Remote manifest is too large");
        let handle = self.open(path, 1, None)?;
        let mut result = Vec::with_capacity(length as usize);
        while (result.len() as u64) < length {
            let mut fields = Vec::new();
            put_bytes(&mut fields, &handle);
            put_u64(&mut fields, result.len() as u64);
            put_u32(&mut fields, length as u32 - result.len() as u32);
            let reply = self.call(READ, &fields)?;
            let mut data = Packet(&reply);
            match data.byte()? {
                DATA => {
                    let chunk = data.bytes()?;
                    ensure!(!chunk.is_empty() && result.len() + chunk.len() <= length as usize, "Invalid manifest length from SFTP");
                    result.extend_from_slice(chunk);
                }
                STATUS => return Err(status_error(data.u32()?, &mut data)),
                _ => bail!("Unexpected SFTP read reply"),
            }
        }
        self.close(&handle)?;
        Ok(result)
    }

    pub fn upload(
        &mut self,
        path: &str,
        input: &mut dyn Read,
        length: u64,
        mut progress: impl FnMut(u64),
    ) -> Result<()> {
        // Create exclusively so a staged symlink cannot redirect a write.
        let handle = self.open(path, 2 | 8 | 32, Some(0o640))?;
        let mut offset = 0;
        let mut buffer = [0; BLOCK];
        while offset < length {
            let mut expected = std::collections::HashMap::new();
            for _ in 0..PIPELINE {
                let len = (length - offset).min(BLOCK as u64) as usize;
                if len == 0 { break; }
                input.read_exact(&mut buffer[..len]).context("Read the local upload source")?;
                let mut fields = Vec::with_capacity(len + 128);
                put_bytes(&mut fields, &handle);
                put_u64(&mut fields, offset);
                put_bytes(&mut fields, &buffer[..len]);
                let id = self.request(WRITE, &fields)?;
                expected.insert(id, len as u64);
                offset += len as u64;
            }
            while !expected.is_empty() {
                let (id, reply) = self.receive_reply()?;
                let len = expected.remove(&id).context("Unexpected SFTP write response ID")?;
                status_ok(&reply).with_context(|| format!("Upload {path}"))?;
                progress(len);
            }
        }
        self.close(&handle)?;
        let info = self.lstat(path)?.context("The staged upload is missing")?;
        ensure!(info.is_file() && info.len == Some(length), "The host reported a different upload size");
        Ok(())
    }

    pub fn upload_file(&mut self, remote: &str, file: &mut File, progress: impl FnMut(u64)) -> Result<()> {
        let length = file.metadata()?.len();
        self.upload(remote, file, length, progress)
    }

    fn open(&mut self, path: &str, flags: u32, permissions: Option<u32>) -> Result<Vec<u8>> {
        let mut fields = Vec::new();
        put_bytes(&mut fields, path.as_bytes());
        put_u32(&mut fields, flags);
        put_u32(&mut fields, if permissions.is_some() { 4 } else { 0 });
        if let Some(mode) = permissions { put_u32(&mut fields, mode); }
        let reply = self.call(OPEN, &fields).with_context(|| format!("Open {path} via SFTP"))?;
        let mut data = Packet(&reply);
        match data.byte()? {
            HANDLE => Ok(data.bytes()?.to_vec()),
            STATUS => Err(status_error(data.u32()?, &mut data)).with_context(|| format!("Open {path} via SFTP")),
            _ => bail!("Unexpected SFTP open reply"),
        }
    }

    fn close(&mut self, handle: &[u8]) -> Result<()> {
        let mut fields = Vec::new();
        put_bytes(&mut fields, handle);
        self.expect_status(CLOSE, &fields)
    }

    fn one_path(&mut self, opcode: u8, path: &str) -> Result<()> {
        let mut fields = Vec::new();
        put_bytes(&mut fields, path.as_bytes());
        self.expect_status(opcode, &fields)
    }

    fn expect_status(&mut self, opcode: u8, fields: &[u8]) -> Result<()> {
        status_ok(&self.call(opcode, fields)?)
    }

    fn call(&mut self, opcode: u8, fields: &[u8]) -> Result<Vec<u8>> {
        let expected = self.request(opcode, fields)?;
        let (id, reply) = self.receive_reply()?;
        ensure!(id == expected, "SFTP reply ID did not match the request");
        Ok(reply)
    }

    fn request(&mut self, opcode: u8, fields: &[u8]) -> Result<u32> {
        self.next_id = self.next_id.wrapping_add(1);
        let id = self.next_id;
        let mut packet = Vec::with_capacity(5 + fields.len());
        packet.push(opcode);
        put_u32(&mut packet, id);
        packet.extend_from_slice(fields);
        self.send(&packet)?;
        Ok(id)
    }

    fn send(&mut self, bytes: &[u8]) -> Result<()> {
        self.transport.write_all(&(bytes.len() as u32).to_be_bytes()).context("Write SFTP request")?;
        self.transport.write_all(bytes).context("Write SFTP request")?;
        self.transport.flush().context("Flush SFTP request")
    }

    fn receive(&mut self) -> Result<Vec<u8>> {
        let mut size = [0; 4];
        self.transport.read_exact(&mut size).context("The SFTP connection ended before confirmation")?;
        let size = u32::from_be_bytes(size) as usize;
        ensure!((1..=1024 * 1024).contains(&size), "Invalid SFTP packet size");
        let mut reply = vec![0; size];
        self.transport.read_exact(&mut reply).context("Read SFTP reply")?;
        Ok(reply)
    }

    fn receive_reply(&mut self) -> Result<(u32, Vec<u8>)> {
        let reply = self.receive()?;
        let mut data = Packet(&reply);
        let opcode = data.byte()?;
        let id = data.u32()?;
        let mut result = Vec::with_capacity(1 + data.0.len());
        result.push(opcode);
        result.extend_from_slice(data.0);
        Ok((id, result))
    }
}

/// Reads the SSH server's Ed25519 host key fingerprint without logging in.
pub fn fingerprint(host: &str, port: u16) -> Result<String> {
    host_fingerprint(&handshake(host, port)?)
}

fn handshake(host: &str, port: u16) -> Result<Session> {
    let mut socket = None;
    let mut error = None;
    for address in (host, port).to_socket_addrs().context("Resolve the SFTP host")? {
        match TcpStream::connect_timeout(&address, Duration::from_secs(6)) {
            Ok(stream) => { socket = Some(stream); break; }
            Err(failure) => error = Some(failure),
        }
    }
    let socket = socket.with_context(|| {
        error.map_or_else(|| "Could not reach the SFTP host".into(), |e| format!("Could not reach the SFTP host ({e})"))
    })?;
    socket.set_nodelay(true)?;
    socket.set_read_timeout(Some(Duration::from_secs(25)))?;
    socket.set_write_timeout(Some(Duration::from_secs(25)))?;
    let mut session = Session::new()?;
    session.set_tcp_stream(socket);
    session.set_timeout(25_000);
    session.method_pref(MethodType::HostKey, "ssh-ed25519")
        .context("Enable Ed25519 host-key verification")?;
    session.handshake().context("Connect to the SSH server")?;
    Ok(session)
}

fn host_fingerprint(session: &Session) -> Result<String> {
    let hash = session.host_key_hash(HashType::Sha256).context("SSH server did not provide a SHA-256 host key")?;
    Ok(format!("SHA256:{}", STANDARD_NO_PAD.encode(hash)))
}

fn status_ok(reply: &[u8]) -> Result<()> {
    let mut packet = Packet(reply);
    ensure!(packet.byte()? == STATUS, "Expected an SFTP status reply");
    let code = packet.u32()?;
    if code != 0 { return Err(status_error(code, &mut packet)); }
    Ok(())
}

fn status_error(code: u32, packet: &mut Packet<'_>) -> anyhow::Error {
    let description = packet.bytes().ok().and_then(|data| std::str::from_utf8(data).ok()).unwrap_or("Unknown error");
    anyhow::anyhow!("SFTP status {code} ({description})")
}

fn put_u32(packet: &mut Vec<u8>, value: u32) { packet.extend_from_slice(&value.to_be_bytes()); }
fn put_u64(packet: &mut Vec<u8>, value: u64) { packet.extend_from_slice(&value.to_be_bytes()); }
fn put_bytes(packet: &mut Vec<u8>, value: &[u8]) {
    put_u32(packet, value.len() as u32);
    packet.extend_from_slice(value);
}

struct Packet<'a>(&'a [u8]);

impl<'a> Packet<'a> {
    fn take(&mut self, length: usize) -> Result<&'a [u8]> {
        ensure!(length <= self.0.len(), "Truncated SFTP reply");
        let (value, rest) = self.0.split_at(length);
        self.0 = rest;
        Ok(value)
    }

    fn byte(&mut self) -> Result<u8> { Ok(self.take(1)?[0]) }
    fn u32(&mut self) -> Result<u32> { Ok(u32::from_be_bytes(self.take(4)?.try_into()?)) }
    fn u64(&mut self) -> Result<u64> { Ok(u64::from_be_bytes(self.take(8)?.try_into()?)) }
    fn bytes(&mut self) -> Result<&'a [u8]> {
        let length = self.u32()? as usize;
        self.take(length)
    }
}
