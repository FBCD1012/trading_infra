//! Immutable storage chunks. A manifest is published only after all chunks are
//! durable. Temporary publications and interrupted windows are never training data.
use super::*;

pub(super) const STORAGE: &str = "wall_process_chunks.v1";
const CHUNK_SCHEMA: &str = "wall_process_chunk.v1";
const CHUNK_FRAMES: usize = 128;
const CHUNK_POINTS: usize = 4096;
const CHUNK_BYTES: usize = 4 * 1024 * 1024;
const WINDOW_BYTES: usize = 256 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Chunk {
    index: usize,
    record_sha256: String,
    frames: usize,
    points: usize,
    payload_bytes: usize,
    first_received_at_ms: i64,
    last_received_at_ms: i64,
}

fn name(index: usize) -> String {
    format!("{index:06}.json")
}

fn describe(row: &Value, start: i64, index: usize) -> Result<Chunk> {
    ensure!(
        row["schema_version"] == CHUNK_SCHEMA
            && row["window_start_ms"] == start
            && row["cutoff_ms"] == start + CUT
            && row["chunk_index"] == index
            && row["actionable"] == false,
        "PROCESS_CHUNK_IDENTITY"
    );
    let frames = row["frames"].as_array().context("PROCESS_CHUNK_FRAMES")?;
    ensure!(
        !frames.is_empty() && frames.len() <= CHUNK_FRAMES,
        "PROCESS_CHUNK_FRAME_LIMIT"
    );
    let mut points = 0;
    let mut bytes = 0;
    for frame in frames {
        let t = frame["received_at_ms"]
            .as_i64()
            .context("PROCESS_CHUNK_CLOCK")?;
        ensure!((start..=start + CUT).contains(&t), "PROCESS_CHUNK_CLOCK");
        points += frame["walls"]
            .as_array()
            .context("PROCESS_CHUNK_WALLS")?
            .len();
        bytes += serde_json::to_vec(frame)?.len();
    }
    ensure!(
        points <= CHUNK_POINTS && bytes <= CHUNK_BYTES,
        "PROCESS_CHUNK_PAYLOAD_LIMIT"
    );
    Ok(Chunk {
        index,
        record_sha256: row["record_sha256"]
            .as_str()
            .context("PROCESS_CHUNK_HASH")?
            .into(),
        frames: frames.len(),
        points,
        payload_bytes: bytes,
        first_received_at_ms: frames[0]["received_at_ms"].as_i64().unwrap(),
        last_received_at_ms: frames.last().unwrap()["received_at_ms"].as_i64().unwrap(),
    })
}

// Atomic writer temporary siblings are recognized but never read as committed
// chunks. Keep them in place for audit; unexpected names fail closed.
fn inventory(dir: &Path) -> Result<(Vec<PathBuf>, Vec<String>)> {
    if !dir.exists() {
        return Ok((vec![], vec![]));
    }
    let mut files = vec![];
    let mut temporary = vec![];
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        ensure!(
            entry.file_type()?.is_file(),
            "PROCESS_CHUNK_UNEXPECTED_ENTRY"
        );
        let filename = entry
            .file_name()
            .into_string()
            .map_err(|_| anyhow::anyhow!("PROCESS_CHUNK_NAME"))?;
        if let Some((base, suffix)) = filename
            .strip_prefix('.')
            .and_then(|s| s.split_once(".tmp."))
        {
            let ordinal = base
                .strip_suffix(".json")
                .context("PROCESS_CHUNK_TEMP_NAME")?;
            ensure!(
                ordinal.len() == 6
                    && ordinal.bytes().all(|b| b.is_ascii_digit())
                    && suffix.split('.').count() == 2
                    && suffix
                        .split('.')
                        .all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())),
                "PROCESS_CHUNK_TEMP_NAME"
            );
            temporary.push(filename);
        } else {
            ensure!(files.len() < MAX_FRAMES, "PROCESS_CHUNK_COUNT_LIMIT");
            files.push(entry.path());
        }
        ensure!(temporary.len() <= MAX_FRAMES, "PROCESS_CHUNK_TEMP_LIMIT");
    }
    files.sort();
    temporary.sort();
    for (i, file) in files.iter().enumerate() {
        ensure!(
            file.file_name().and_then(|s| s.to_str()) == Some(name(i).as_str()),
            "PROCESS_CHUNK_MISSING_OR_EXTRA"
        );
    }
    Ok((files, temporary))
}

fn read_chunk(path: &Path) -> Result<Value> {
    ensure!(
        fs::symlink_metadata(path)?.file_type().is_file()
            && fs::metadata(path)?.len() <= (CHUNK_BYTES + 4096) as u64,
        "PROCESS_CHUNK_FILE_LIMIT"
    );
    read_record(path).with_context(|| format!("process chunk {}", path.display()))
}

pub(super) fn interrupted(window: &Path, start: i64) -> Result<Value> {
    let (files, temporary) = inventory(&window.join("chunks"))?;
    let mut chunks = vec![];
    for (i, path) in files.iter().enumerate() {
        let row = read_chunk(path)?;
        let chunk = describe(&row, start, i)?;
        // Parse even rejected/incomplete evidence; valid JSON/seal alone is not
        // proof of a readable ProcessFrame schema.
        let _: Vec<ProcessFrame> = serde_json::from_value(row["frames"].clone())?;
        chunks.push(chunk);
    }
    validate_totals(&chunks)?;
    let mut row = json!({"schema_version":PROTOCOL,"window_start_ms":start,"cutoff_ms":start+CUT,
        "frames":[],"features":null,"rejection":"PROCESS_RESTART_DURING_WINDOW","actionable":false});
    if !chunks.is_empty() || !temporary.is_empty() {
        set_manifest(&mut row, &chunks);
        row["unpublished_temporary_files"] = json!(temporary);
    }
    Ok(row)
}

fn validate_totals(chunks: &[Chunk]) -> Result<()> {
    ensure!(
        chunks.len() <= MAX_FRAMES && chunks.iter().map(|c| c.frames).sum::<usize>() <= MAX_FRAMES,
        "PROCESS_CHUNK_COUNT_LIMIT"
    );
    ensure!(
        chunks.iter().map(|c| c.payload_bytes).sum::<usize>() <= WINDOW_BYTES,
        "PROCESS_WINDOW_BYTE_LIMIT"
    );
    Ok(())
}
pub(super) fn set_manifest(row: &mut Value, chunks: &[Chunk]) {
    row["storage_protocol"] = json!(STORAGE);
    row["chunks"] = json!(chunks);
    row["frame_count"] = json!(chunks.iter().map(|c| c.frames).sum::<usize>());
    row["point_count"] = json!(chunks.iter().map(|c| c.points).sum::<usize>());
    row["payload_bytes"] = json!(chunks.iter().map(|c| c.payload_bytes).sum::<usize>());
}

/// Validates the complete manifest and all chunks before the caller may publish
/// any result. The visitor must not treat a prefix as a successfully read window.
pub(super) fn visit(
    window: &Path,
    row: &Value,
    mut accept: impl FnMut(ProcessFrame) -> Result<()>,
) -> Result<()> {
    let start = row["window_start_ms"]
        .as_i64()
        .context("PROCESS_WINDOW_IDENTITY")?;
    ensure!(
        start > 0
            && start < i64::MAX - WINDOW
            && start % WINDOW == 0
            && row["schema_version"] == PROTOCOL
            && row["cutoff_ms"] == start + CUT
            && row["actionable"] == false,
        "PROCESS_EVIDENCE_IDENTITY"
    );
    let (files, _) = inventory(&window.join("chunks"))?;
    if row.get("storage_protocol").is_none() {
        ensure!(
            files.is_empty() && row.get("chunks").is_none(),
            "PROCESS_UNREFERENCED_CHUNKS"
        );
        let frames: Vec<ProcessFrame> = serde_json::from_value(row["frames"].clone())?;
        ensure!(
            frames.len() <= MAX_FRAMES
                && frames.iter().map(|f| f.walls.len()).sum::<usize>() <= MAX_POINTS,
            "PROCESS_EVIDENCE_LIMIT"
        );
        for frame in frames {
            accept(frame)?;
        }
        return Ok(());
    }
    ensure!(
        row["storage_protocol"] == STORAGE && row["frames"] == json!([]),
        "PROCESS_STORAGE_PROTOCOL"
    );
    let expected: Vec<Chunk> = serde_json::from_value(row["chunks"].clone())?;
    ensure!(
        files.len() == expected.len(),
        "PROCESS_CHUNK_MISSING_OR_EXTRA"
    );
    let mut actual = vec![];
    for (i, path) in files.iter().enumerate() {
        let chunk = read_chunk(path)?;
        let descriptor = describe(&chunk, start, i)?;
        ensure!(descriptor == expected[i], "PROCESS_CHUNK_MANIFEST_MISMATCH");
        actual.push(descriptor);
        validate_totals(&actual)?;
        let frames: Vec<ProcessFrame> = serde_json::from_value(chunk["frames"].clone())?;
        for frame in frames {
            accept(frame)?;
        }
    }
    ensure!(
        row["frame_count"] == json!(actual.iter().map(|c| c.frames).sum::<usize>())
            && row["point_count"] == json!(actual.iter().map(|c| c.points).sum::<usize>())
            && row["payload_bytes"] == json!(actual.iter().map(|c| c.payload_bytes).sum::<usize>()),
        "PROCESS_CHUNK_TOTAL_MISMATCH"
    );
    Ok(())
}

/// V2 replay keeps every existing integrity check, but an already durable
/// legacy window is no longer made semantically ineligible only because the
/// aggregate number of wall points exceeded the former in-memory collector
/// budget. Frames are decoded one at a time so replay does not create a second
/// whole-window allocation.
pub(super) fn visit_v2(
    window: &Path,
    row: &Value,
    mut accept: impl FnMut(ProcessFrame) -> Result<()>,
) -> Result<()> {
    let start = row["window_start_ms"]
        .as_i64()
        .context("PROCESS_WINDOW_IDENTITY")?;
    ensure!(
        start > 0
            && start < i64::MAX - WINDOW
            && start % WINDOW == 0
            && row["schema_version"] == PROTOCOL
            && row["cutoff_ms"] == start + CUT
            && row["actionable"] == false,
        "PROCESS_EVIDENCE_IDENTITY"
    );
    let (files, _) = inventory(&window.join("chunks"))?;
    if row.get("storage_protocol").is_none() {
        ensure!(
            files.is_empty() && row.get("chunks").is_none(),
            "PROCESS_UNREFERENCED_CHUNKS"
        );
        let frames = row["frames"]
            .as_array()
            .context("PROCESS_EVIDENCE_FRAMES")?;
        ensure!(frames.len() <= MAX_FRAMES, "PROCESS_EVIDENCE_LIMIT");
        for value in frames {
            let frame: ProcessFrame = serde_json::from_value(value.clone())?;
            ensure!(
                frame.walls.len() <= MAX_POINTS,
                "PROCESS_SINGLE_FRAME_LIMIT"
            );
            accept(frame)?;
        }
        return Ok(());
    }
    ensure!(
        row["storage_protocol"] == STORAGE && row["frames"] == json!([]),
        "PROCESS_STORAGE_PROTOCOL"
    );
    let expected: Vec<Chunk> = serde_json::from_value(row["chunks"].clone())?;
    ensure!(
        files.len() == expected.len(),
        "PROCESS_CHUNK_MISSING_OR_EXTRA"
    );
    let mut actual = vec![];
    for (i, path) in files.iter().enumerate() {
        let chunk = read_chunk(path)?;
        let descriptor = describe(&chunk, start, i)?;
        ensure!(descriptor == expected[i], "PROCESS_CHUNK_MANIFEST_MISMATCH");
        actual.push(descriptor);
        validate_totals(&actual)?;
        let frames = chunk["frames"].as_array().context("PROCESS_CHUNK_FRAMES")?;
        for value in frames {
            accept(serde_json::from_value(value.clone())?)?;
        }
    }
    ensure!(
        row["frame_count"] == json!(actual.iter().map(|c| c.frames).sum::<usize>())
            && row["point_count"] == json!(actual.iter().map(|c| c.points).sum::<usize>())
            && row["payload_bytes"] == json!(actual.iter().map(|c| c.payload_bytes).sum::<usize>()),
        "PROCESS_CHUNK_TOTAL_MISMATCH"
    );
    Ok(())
}

impl ProcessStore {
    pub(super) fn append_frame(&mut self, frame: ProcessFrame) -> Result<()> {
        let bytes = serde_json::to_vec(&frame)?.len();
        ensure!(
            bytes <= CHUNK_BYTES && frame.walls.len() <= CHUNK_POINTS,
            "PROCESS_SINGLE_FRAME_LIMIT"
        );
        ensure!(self.window_frames < MAX_FRAMES, "PROCESS_FRAME_LIMIT");
        ensure!(
            self.window_bytes + bytes <= WINDOW_BYTES,
            "PROCESS_WINDOW_BYTE_LIMIT"
        );
        if self.frames.len() >= CHUNK_FRAMES
            || self.points + frame.walls.len() > CHUNK_POINTS
            || self.buffer_bytes + bytes > CHUNK_BYTES
        {
            self.flush_pending()?;
        }
        self.window_frames += 1;
        self.window_bytes += bytes;
        self.buffer_bytes += bytes;
        self.points += frame.walls.len();
        self.frames.push(frame);
        Ok(())
    }

    /// Ordered worker shutdown calls this too. No I/O in Drop and no attempt to
    /// manufacture the rest of a partially observed 180-second window.
    pub fn flush_pending(&mut self) -> Result<()> {
        if self.frames.is_empty() {
            return Ok(());
        }
        let i = self.chunks.len();
        let row=self.save(self.start,&format!("chunks/{}",name(i)),json!({
            "schema_version":CHUNK_SCHEMA,"window_start_ms":self.start,"cutoff_ms":self.start+CUT,
            "chunk_index":i,"frames":self.frames,"actionable":false
        }))?;
        let descriptor = describe(&row, self.start, i)?;
        self.chunks.push(descriptor);
        self.frames.clear();
        self.points = 0;
        self.buffer_bytes = 0;
        Ok(())
    }
}
