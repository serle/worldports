//! The cases of descriptors on a Unix stream, whose receives follow bytes and not messages.

use std::{format, io::ErrorKind, vec::Vec};

use super::{
    Breach,
    case::{Case, SOON, blocking, nothing_yet_rescued},
    handles::cut_of,
    net_waits::fill,
};
use crate::{AsDescriptor, Net, ReceivedFdOf, World};

/// The receive every check of these cases goes through.
const RECV: &str = "net.unix_stream_recv_fds_by";

/// Checks where a receive of a Unix stream ends, and which of its bytes bring a descriptor.
///
/// - Three sends, the second with a descriptor, are one receive of the first two and the
///   descriptor, and one of the third.
/// - Two messages and their descriptors in one send are one receive of both, the descriptors in
///   the order sent, after those the caller held.
/// - Two sends with a descriptor each are two receives.
/// - A send read in parts gives its descriptor with the first part.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn stream_fds_reads<W: World>(w: &W) -> Result<(), Breach> {
    let (case, net) = (Case::new("stream_fds_reads", w.clock()), w.net());
    let pair = || case.setup("net.unix_stream_pair", net.unix_stream_pair());
    let ((a, b), (first, its_peer), (second, seconds_peer)) = (pair()?, pair()?, pair()?);
    let send = |fds: &[&(dyn AsDescriptor<W::Net> + Sync)], bytes: &[u8]| {
        let sent = case.setup("net.unix_stream_send_fds_by", net.unix_stream_send_fds_by(&a, fds, bytes, case.after(SOON)))?;
        case.ensure(sent == Some(bytes.len()), "net.unix_stream_send_fds_by", || {
            format!("sent {sent:?} of {} bytes to a stream with room", bytes.len())
        })
    };
    let mut fds = Vec::with_capacity(6);
    let receive = |fds: &mut Vec<ReceivedFdOf<W>>, room: usize, want: &[u8], held: usize| {
        let mut buf = [0u8; 64];
        let got = case.setup(RECV, net.unix_stream_recv_fds_by(&b, &mut buf[..room], fds, case.after(SOON)))?;
        case.ensure(got == Some(want.len()) && buf.starts_with(want) && fds.len() == held, RECV, || {
            let (n, want) = (got.unwrap_or(0).min(room), want.escape_ascii());
            format!("received \"{}\" and held {} descriptors, not \"{want}\" and {held}", buf[..n].escape_ascii(), fds.len())
        })
    };

    send(&[], b"SPX ")?;
    send(&[&first], b"6050")?;
    send(&[], b".25 ")?;
    receive(&mut fds, 64, b"SPX 6050", 1)?;
    receive(&mut fds, 64, b".25 ", 1)?;

    send(&[&second, &first], b"buy sell")?;
    receive(&mut fds, 64, b"buy sell", 3)?;

    send(&[&first], b"bid")?;
    send(&[&second], b"ask")?;
    receive(&mut fds, 64, b"bid", 4)?;
    receive(&mut fds, 64, b"ask", 5)?;

    send(&[&first], b"last")?;
    receive(&mut fds, 2, b"la", 6)?;
    receive(&mut fds, 64, b"st", 6)?;

    let peers = [&its_peer, &seconds_peer, &its_peer, &its_peer, &seconds_peer, &its_peer];
    for (n, (fd, peer)) in fds.into_iter().zip(peers).enumerate() {
        let received = case.setup("net.received_socket", net.received_socket(fd).map_err(|e| e.error))?;
        case.setup("net.send", net.send(&received, b"!"))?;
        let answer = case.served("net.recv", net.recv(peer, &mut [0; 2]))?;
        case.ensure(matches!(answer, Ok(Some(1))), RECV, || {
            format!("descriptor {n} received is not the one sent: a byte sent on it reached its peer as {answer:?}")
        })?;
    }
    Ok(())
}

/// Checks the edges of descriptors on a Unix stream.
///
/// - More descriptors than the caller's `Vec` has room for are refused with
///   [`FdsTruncated`](crate::FdsTruncated), holding those that arrived and the count of the bytes
///   in the buffer, the `Vec` left as it was and not grown; the bytes after them are received.
/// - A descriptor with no byte to carry it is refused.
/// - A send to a full stream answers "nothing yet" at its deadline, and no descriptor of it
///   arrives; a receive of an empty one answers so too.
/// - What a peer sent before it closed is received, descriptor included, then the close; a send
///   to it is `BrokenPipe`.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn stream_fds_edges<W: World>(w: &W) -> Result<(), Breach> {
    let (case, net) = (Case::new("stream_fds_edges", w.clock()), w.net());
    let pair = || case.setup("net.unix_stream_pair", net.unix_stream_pair());
    let (a, b) = pair()?;
    let send = |fds: &[&(dyn AsDescriptor<W::Net> + Sync)], bytes: &[u8]| case.setup("net.unix_stream_send_fds_by", net.unix_stream_send_fds_by(&a, fds, bytes, case.after(SOON)));
    let mut buf = [0u8; 64];

    let mut fds = Vec::with_capacity(1);
    let room = fds.capacity();
    let many: Vec<&(dyn AsDescriptor<W::Net> + Sync)> = (0..=room).map(|_| &a as &(dyn AsDescriptor<W::Net> + Sync)).collect();
    send(&many, b"SPX ")?;
    send(&[&a], b"6050")?;
    let cut = cut_of::<W, _>(&case, RECV, net.unix_stream_recv_fds_by(&b, &mut buf, &mut fds, case.after(SOON)))?;
    case.ensure(cut.fds_cut && !cut.bytes_cut && cut.bytes == 4 && cut.fds.len() == room && buf.starts_with(b"SPX "), RECV, || {
        format!("refused {} descriptors into room for {room} as {cut:?}, not its descriptors cut to {room}", room + 1)
    })?;
    case.ensure(fds.is_empty() && fds.capacity() == room, RECV, || {
        format!("a refused receive left {} descriptors in the caller's `Vec`, of capacity {} and not {room}", fds.len(), fds.capacity())
    })?;
    // It holds a copy of `a`, which would keep the stream open past the close below.
    drop(cut);
    let next = case.setup(RECV, net.unix_stream_recv_fds_by(&b, &mut buf, &mut fds, case.after(SOON)))?;
    case.ensure(next == Some(4) && buf.starts_with(b"6050") && fds.len() == 1, RECV, || {
        format!("received {next:?} bytes and {} descriptors after a refused receive, not 4 and 1", fds.len())
    })?;
    fds.clear();

    let bare = case.served("net.unix_stream_send_fds", net.unix_stream_send_fds(&a, &[&a], b""))?;
    case.ensure(matches!(&bare, Err(e) if e.kind() == ErrorKind::InvalidInput), "net.unix_stream_send_fds", || {
        format!("answered {bare:?} for a descriptor with no byte to carry it, not `InvalidInput`")
    })?;

    case.nothing_by(RECV, |by| net.unix_stream_recv_fds_by(&b, &mut buf, &mut fds, by))?;
    fill(net, &case, &a)?;
    case.nothing_by("net.unix_stream_send_fds_by", |by| net.unix_stream_send_fds_by(&a, &[&a], &[1; 4096], by))?;
    while case.setup("net.unix_stream_recv_fds", net.unix_stream_recv_fds(&b, &mut [0; 4096], &mut fds))?.is_some_and(|n| n > 0) {}
    case.ensure(fds.is_empty(), "net.unix_stream_send_fds_by", || {
        format!("{} descriptors arrived of sends that answered \"nothing yet\"", fds.len())
    })?;

    send(&[&b], b"last")?;
    drop(a);
    let last = case.setup(RECV, net.unix_stream_recv_fds_by(&b, &mut buf, &mut fds, case.after(SOON)))?;
    case.ensure(last == Some(4) && fds.len() == 1, RECV, || {
        format!("received {last:?} bytes and {} descriptors of a peer that sent 4 and 1 and closed", fds.len())
    })?;
    let closed = case.setup(RECV, net.unix_stream_recv_fds_by(&b, &mut buf, &mut fds, case.after(SOON)))?;
    case.ensure(closed == Some(0), RECV, || format!("answered {closed:?} for a closed peer, not `Some(0)`"))?;
    let broken = case.served("net.unix_stream_send_fds", net.unix_stream_send_fds(&b, &[&b], b"!"))?;
    case.ensure(matches!(&broken, Err(e) if e.kind() == ErrorKind::BrokenPipe), "net.unix_stream_send_fds", || {
        format!("answered {broken:?} for a closed peer, not `BrokenPipe`")
    })
}

/// Checks that the plain calls answer "nothing yet" at once on sockets made blocking: a receive
/// with nothing waiting, and a send to a full stream.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn stream_fds_nothing_yet<W: World>(w: &W) -> Result<(), Breach> {
    let (case, net) = (Case::new("stream_fds_nothing_yet", w.clock()), w.net());
    let (a, b) = case.setup("net.unix_stream_pair", net.unix_stream_pair())?;
    blocking(w, &case, &a)?;
    let (late, peer) = (net.clone(), b);
    let mut fds = Vec::with_capacity(1);
    nothing_yet_rescued(
        w,
        &case,
        "net.unix_stream_recv_fds",
        || net.unix_stream_recv_fds(&a, &mut [0; 8], &mut fds),
        move || drop(late.send(&peer, b"late")),
    )?;
    let (a, b) = case.setup("net.unix_stream_pair", net.unix_stream_pair())?;
    fill(net, &case, &a)?;
    blocking(w, &case, &a)?;
    let late = net.clone();
    let drain = move || while late.recv(&b, &mut [0; 4096]).is_ok_and(|n| n.is_some_and(|n| n > 0)) {};
    nothing_yet_rescued(w, &case, "net.unix_stream_send_fds", || net.unix_stream_send_fds(&a, &[&a], &[1; 4096]), drain)
}
