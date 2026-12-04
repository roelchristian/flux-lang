//! Cumulative wire-byte admission for explicit effects. Host-created
//! buffers, compiler source, and internal decoding are separate resources.
use super::phase_detail::host_io;
use std::{
    cell::Cell,
    fmt,
    io::{self, BufRead, Read, Write},
};

/// Optional independent wire-byte limits for an execution. A zero limit
/// permits empty input and rejects any nonempty payload; `None` is unlimited.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct IoLimits {
    pub max_input_bytes: Option<u64>,
    pub max_output_bytes: Option<u64>,
}

impl IoLimits {
    /// Apply the limits to executions started directly by this closure.
    /// A run reentered by an I/O callback starts with independent limits
    /// and counters unless the callback explicitly opts in to its own.
    pub fn during<T>(self, run: impl FnOnce() -> T) -> T {
        struct Request(Option<IoLimits>);
        impl Drop for Request {
            fn drop(&mut self) {
                REQUESTED.set(self.0);
            }
        }
        let _request = Request(REQUESTED.replace(Some(self)));
        run()
    }
}

/// Admitted wire bytes in one execution. Output counts bytes accepted by
/// the sink, including successful prefixes and private export staging.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct IoMetrics {
    pub input_bytes: u64,
    pub output_bytes: u64,
}

#[derive(Clone, Copy)]
struct State {
    limits: IoLimits,
    metrics: IoMetrics,
}

thread_local! {
    static REQUESTED: Cell<Option<IoLimits>> = const { Cell::new(None) };
    static ACTIVE: Cell<Option<State>> = const { Cell::new(None) };
}

pub(crate) struct Scope {
    request: Option<IoLimits>,
    previous: Option<State>,
}

impl Scope {
    pub(crate) fn enter() -> Self {
        let request = REQUESTED.take();
        let active = State {
            limits: request.unwrap_or_default(),
            metrics: IoMetrics::default(),
        };
        Self {
            request,
            previous: ACTIVE.replace(Some(active)),
        }
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        ACTIVE.set(self.previous);
        REQUESTED.set(self.request);
    }
}

#[cfg(test)]
fn limits() -> IoLimits {
    ACTIVE
        .get()
        .map_or_else(IoLimits::default, |state| state.limits)
}

pub(crate) fn metrics() -> IoMetrics {
    ACTIVE
        .get()
        .map_or_else(IoMetrics::default, |state| state.metrics)
}

fn remaining_input() -> Option<u64> {
    let state = ACTIVE.get()?;
    Some(state.limits.max_input_bytes? - state.metrics.input_bytes)
}

pub(crate) fn remaining_output() -> Option<u64> {
    let state = ACTIVE.get()?;
    Some(state.limits.max_output_bytes? - state.metrics.output_bytes)
}

fn charge(n: usize, total: impl FnOnce(&mut IoMetrics) -> &mut u64) {
    if n != 0 {
        if let Some(mut state) = ACTIVE.get() {
            let count = total(&mut state.metrics);
            *count = count.saturating_add(n as u64);
            ACTIVE.set(Some(state));
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum IoStop {
    InputLimit,
    OutputLimit,
    Cancelled,
}

impl IoStop {
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::InputLimit => "runtime input byte limit exceeded",
            Self::OutputLimit => "runtime output byte limit exceeded",
            Self::Cancelled => super::cancellation::CANCELLED,
        }
    }

    pub(crate) fn from_error(error: &io::Error) -> Option<Self> {
        error.get_ref()?.downcast_ref::<Self>().copied()
    }
}

impl fmt::Display for IoStop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for IoStop {}

impl From<IoStop> for io::Error {
    fn from(stop: IoStop) -> Self {
        // Do not use Interrupted: ordinary std I/O loops retry that forever.
        io::Error::other(stop)
    }
}

fn checkpoint() -> Result<(), IoStop> {
    super::cancellation::poll().map_err(|_| IoStop::Cancelled)
}

/// Check the whole emission before touching a known destination. Actual
/// transfer is still debited by the writer rather than by preflight.
pub(crate) fn check_output(bytes: usize) -> Result<(), IoStop> {
    checkpoint()?;
    if remaining_output().is_some_and(|remaining| bytes as u64 > remaining) {
        return Err(IoStop::OutputLimit);
    }
    Ok(())
}

pub(crate) struct MeteredRead<R>(R);

impl<R> MeteredRead<R> {
    pub(crate) fn new(reader: R) -> Self {
        Self(reader)
    }
}

impl<R: Read> Read for MeteredRead<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        checkpoint()?;
        let cap = remaining_input().unwrap_or(u64::MAX);
        if cap == 0 {
            // Plain Read has no non-consuming EOF test. One rejected probe
            // byte is never delivered to the decoder or debited as input.
            let n = host_io(|| self.0.read(&mut [0]))?;
            checkpoint()?;
            return if n == 0 {
                Ok(0)
            } else {
                Err(IoStop::InputLimit.into())
            };
        }
        let offered = (out.len() as u64).min(cap) as usize;
        let n = host_io(|| self.0.read(&mut out[..offered]))?;
        if n > offered {
            return Err(io::Error::other("invalid count returned by host input"));
        }
        charge(n, |metrics| &mut metrics.input_bytes);
        checkpoint()?;
        Ok(n)
    }
}

/// Buffers may prefetch, or return the same slice for several peeks. Count
/// only `consume`. At exhaustion, inspect the next byte without eating it.
pub(crate) struct MeteredBufRead<R> {
    reader: R,
    exposed: usize,
}

impl<R> MeteredBufRead<R> {
    pub(crate) fn new(reader: R) -> Self {
        Self { reader, exposed: 0 }
    }
}

impl<R: BufRead> Read for MeteredBufRead<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        self.exposed = 0;
        MeteredRead::new(&mut self.reader).read(out)
    }
}

impl<R: BufRead> BufRead for MeteredBufRead<R> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        checkpoint()?;
        let reader = &mut self.reader;
        let bytes = host_io(move || reader.fill_buf())?;
        checkpoint()?;
        let cap = remaining_input().unwrap_or(u64::MAX);
        self.exposed = (bytes.len() as u64).min(cap) as usize;
        if cap == 0 && !bytes.is_empty() {
            return Err(IoStop::InputLimit.into());
        }
        Ok(&bytes[..self.exposed])
    }

    fn consume(&mut self, amount: usize) {
        let consumed = amount.min(self.exposed);
        host_io(|| self.reader.consume(consumed));
        self.exposed -= consumed;
        charge(consumed, |metrics| &mut metrics.input_bytes);
    }
}

pub(crate) struct MeteredWrite<W>(W);

impl<W> MeteredWrite<W> {
    pub(crate) fn new(writer: W) -> Self {
        Self(writer)
    }
}

impl<W: Write> Write for MeteredWrite<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        check_output(bytes.len())?;
        let n = host_io(|| self.0.write(bytes))?;
        if n > bytes.len() {
            return Err(io::Error::other("invalid count returned by host output"));
        }
        charge(n, |metrics| &mut metrics.output_bytes);
        checkpoint()?;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        checkpoint()?;
        host_io(|| self.0.flush())?;
        checkpoint()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn with_limits<T>(input: u64, output: u64, run: impl FnOnce() -> T) -> T {
        IoLimits {
            max_input_bytes: Some(input),
            max_output_bytes: Some(output),
        }
        .during(|| {
            let _scope = Scope::enter();
            run()
        })
    }

    #[test]
    fn exact_plain_eof_admits_no_probe_byte_and_reentry_is_scoped() {
        with_limits(3, 0, || {
            let mut first = MeteredRead::new(Cursor::new(b"abc"));
            let mut bytes = Vec::new();
            first.read_to_end(&mut bytes).unwrap();
            assert_eq!(bytes, b"abc");
            assert_eq!(metrics().input_bytes, 3);
            {
                let _nested = Scope::enter();
                assert_eq!(limits(), IoLimits::default());
                assert_eq!(metrics(), IoMetrics::default());
                let mut b = [0; 4];
                MeteredRead::new(Cursor::new(b"next"))
                    .read_exact(&mut b)
                    .unwrap();
                assert_eq!(b, *b"next");
            }
            assert_eq!(metrics().input_bytes, 3);
            let stop = MeteredRead::new(Cursor::new(b"excess"))
                .read(&mut [0; 1])
                .unwrap_err();
            assert_eq!(IoStop::from_error(&stop), Some(IoStop::InputLimit));
            assert_eq!(metrics().input_bytes, 3);
            assert_eq!(check_output(0), Ok(()));
            assert_eq!(check_output(1), Err(IoStop::OutputLimit));
        });
    }

    #[test]
    fn buffered_peeks_do_not_debit_or_consume_an_unadmitted_byte() {
        with_limits(2, 0, || {
            // Exercise multibyte content before any line decoding.
            let mut raw = Cursor::new("αx".as_bytes());
            let mut input = MeteredBufRead::new(&mut raw);
            assert_eq!(input.fill_buf().unwrap(), "α".as_bytes());
            assert_eq!(input.fill_buf().unwrap(), "α".as_bytes());
            assert_eq!(metrics().input_bytes, 0);
            input.consume(2);
            assert_eq!(metrics().input_bytes, 2);
            assert_eq!(
                IoStop::from_error(&input.fill_buf().unwrap_err()),
                Some(IoStop::InputLimit)
            );
            assert_eq!(raw.position(), 2);
        });
    }

    #[test]
    fn partial_transfer_survives_real_host_failures_and_interrupted_retry() {
        struct Partial(usize);
        impl Read for Partial {
            fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
                self.0 += 1;
                match self.0 {
                    1 => Err(io::ErrorKind::Interrupted.into()),
                    2 => {
                        bytes[0] = b'x';
                        Ok(1)
                    }
                    _ => Err(io::ErrorKind::BrokenPipe.into()),
                }
            }
        }
        impl Write for Partial {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                self.0 += 1;
                match self.0 {
                    1 => Err(io::ErrorKind::Interrupted.into()),
                    2 => Ok(1),
                    _ => Err(io::ErrorKind::BrokenPipe.into()),
                }
            }
            fn flush(&mut self) -> io::Result<()> {
                Err(io::ErrorKind::BrokenPipe.into())
            }
        }
        with_limits(4, 4, || {
            let reason = MeteredRead::new(Partial(0))
                .read_exact(&mut [0; 2])
                .unwrap_err();
            assert_eq!(reason.kind(), io::ErrorKind::BrokenPipe);
            assert_eq!(IoStop::from_error(&reason), None);
            assert_eq!(check_output(4), Ok(()));
            assert_eq!(metrics().output_bytes, 0);
            let mut output = MeteredWrite::new(Partial(0));
            assert_eq!(
                output.write_all(b"ok").unwrap_err().kind(),
                io::ErrorKind::BrokenPipe
            );
            assert!(output.flush().is_err());
            assert_eq!(
                metrics(),
                IoMetrics {
                    input_bytes: 1,
                    output_bytes: 1
                }
            );
            assert_eq!(check_output(4), Err(IoStop::OutputLimit));
        });
    }
}
