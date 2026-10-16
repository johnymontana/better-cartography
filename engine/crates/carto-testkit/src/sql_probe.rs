//! Private native DuckDB execution fixtures. The volatile scalar runs inside the
//! actual aggregate before any output row, never in a substituted SQL executor.
use duckdb::core::{DataChunkHandle, LogicalTypeId};
use duckdb::vscalar::{ScalarFunctionSignature, VScalar};
use duckdb::vtab::arrow::WritableVector;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

pub const CEILING: Duration = Duration::from_secs(30);
pub const AGGREGATE: &str =
    "SELECT sum(carto_execution_probe(i)) AS total FROM range(1000000000) q(i)";

pub struct ExecutionProbe {
    pub calls: AtomicUsize,
    pub catalog_owners: AtomicUsize,
    pub token: Arc<AtomicBool>,
    hold: Mutex<Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>>,
}
impl ExecutionProbe {
    pub fn held(token: Arc<AtomicBool>) -> (Arc<Self>, mpsc::Receiver<()>, mpsc::Sender<()>) {
        let (reached, waiting) = mpsc::channel();
        let (release, released) = mpsc::channel();
        (
            Arc::new(Self {
                calls: AtomicUsize::new(0),
                catalog_owners: AtomicUsize::new(0),
                token,
                hold: Mutex::new(Some((reached, released))),
            }),
            waiting,
            release,
        )
    }
    pub fn install(self: &Arc<Self>, connection: &duckdb::Connection) -> duckdb::Result<()> {
        connection.execute_batch("SET threads=1")?;
        connection.register_scalar_function_with_state::<ProbeScalar>(
            "carto_execution_probe",
            &ProbeState {
                probe: self.clone(),
                catalog_owned: false,
            },
        )
    }
}
struct ProbeState {
    probe: Arc<ExecutionProbe>,
    catalog_owned: bool,
}
impl Clone for ProbeState {
    fn clone(&self) -> Self {
        self.probe.catalog_owners.fetch_add(1, Ordering::AcqRel);
        Self {
            probe: self.probe.clone(),
            catalog_owned: true,
        }
    }
}
impl Drop for ProbeState {
    fn drop(&mut self) {
        if self.catalog_owned {
            self.probe.catalog_owners.fetch_sub(1, Ordering::AcqRel);
        }
    }
}
struct ProbeScalar;
impl VScalar for ProbeScalar {
    type State = ProbeState;
    fn invoke(
        state: &Self::State,
        input: &mut DataChunkHandle,
        output: &mut dyn WritableVector,
    ) -> Result<(), Box<dyn std::error::Error>> {
        state.probe.calls.fetch_add(1, Ordering::AcqRel);
        let held = state.probe.hold.lock().unwrap().take();
        if let Some((reached, release)) = held {
            reached.send(())?;
            release.recv_timeout(CEILING)?;
        }
        let len = input.len();
        let values = input.flat_vector(0);
        // Native signature is BIGINT -> BIGINT; copy only this chunk's live rows.
        let values = unsafe { values.as_slice_with_len::<i64>(len) };
        let mut output = output.flat_vector();
        let output = unsafe { output.as_mut_slice_with_len::<i64>(len) };
        output[..len].copy_from_slice(values);
        Ok(())
    }
    fn signatures() -> Vec<ScalarFunctionSignature> {
        vec![ScalarFunctionSignature::exact(
            vec![LogicalTypeId::Bigint.into()],
            LogicalTypeId::Bigint.into(),
        )]
    }
    fn volatile() -> bool {
        true
    }
}
