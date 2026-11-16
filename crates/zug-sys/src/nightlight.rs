//! SYS-17 Night Light state toggle (CloudStore `BlueLightReductionState`).
//!
//! Windows stores the current on/off state in
//! `HKCU\Software\Microsoft\Windows\CurrentVersion\CloudStore\Store\DefaultAccount\Current\default$windows.data.bluelightreduction.bluelightreductionstate\windows.data.bluelightreduction.bluelightreductionstate`
//! as a `REG_BINARY` value named `Data`. Microsoft does not document
//! this format (it is the same CloudStore + Bond CompactBinary v1
//! encoding reverse-engineered by `zomfg/NightLightLibrary` and
//! `win-nightlight-lib`): the `Data` blob is a marshaled CB v1 struct
//! ("CB" magic `43 42 01 00`) wrapping a `list<int8>` inner payload.
//!
//! The inner state schema (field ids are absolute, Bond defaults apply
//! when a field is absent):
//!
//! | Field | Bond type | Meaning |
//! |---|---|---|
//! | 0 | `BT_INT32` | On-now: present with value `0` when Night Light is on, absent when off. |
//! | 10 | `BT_INT32` | Transition cause: `1` manual, `0` scheduled (absent). |
//! | 20 | `BT_UINT64` | FILETIME of the last on/off change. |
//! | 30 | `BT_BOOL` | Usable (absent means `true`). |
//!
//! Turning Night Light on/off writes *only* this state value (the
//! schedule/settings value is untouched): set or clear field 0, set
//! field 10 to `1` (manual), stamp field 20 with the current FILETIME,
//! and advance the envelope timestamp to
//! `max(now_unix_seconds, previous + 2)`. Unknown fields at every level
//! are preserved verbatim; a blob that does not parse is rejected with
//! an error instead of being mangled by blind byte patching (older
//! Raycast versions broke here by patching a fixed offset — offsets
//! shift when optional fields are present, so this parser walks the
//! Bond field headers and splices only the timestamp varint and the
//! payload list).
//!
//! [`parse_state`] decodes a blob for tests and for
//! [`toggle_state_blob`]; the native half ([`toggle_night_light_native`])
//! reads/writes the HKCU value. [`crate::exec`] gates every call
//! through [`zug_platform::skip_if_dry_run`] first, so lab/tests only
//! ever see the recorded [`crate::catalog::plan_effects`] rows.

use std::fmt;

// ---------------------------------------------------------------------------
// Bond CompactBinary v1 primitives (read/write).
// ---------------------------------------------------------------------------

/// CB v1 marshaled header magic + version 1 (`43 42 01 00`).
pub const CB_MAGIC: [u8; 4] = [0x43, 0x42, 0x01, 0x00];

const BT_STOP: u8 = 0;
const BT_BOOL: u8 = 2;
const BT_UINT8: u8 = 3;
const BT_UINT16: u8 = 4;
const BT_UINT32: u8 = 5;
const BT_UINT64: u8 = 6;
const BT_FLOAT: u8 = 7;
const BT_DOUBLE: u8 = 8;
const BT_STRING: u8 = 9;
const BT_STRUCT: u8 = 10;
const BT_LIST: u8 = 11;
const BT_SET: u8 = 12;
const BT_MAP: u8 = 13;
const BT_INT8: u8 = 14;
const BT_INT16: u8 = 15;
const BT_INT32: u8 = 16;
const BT_INT64: u8 = 17;
const BT_WSTRING: u8 = 18;

/// Bond varint (LEB128) encoder.
fn write_varint(mut value: u64, out: &mut Vec<u8>) {
    loop {
        let mut byte = (value & 0x7F) as u8;
        value >>= 7;
        if value != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if value == 0 {
            break;
        }
    }
}

/// ZigZag encode a signed 64-bit value (Bond signed integers).
fn zigzag_encode(value: i64) -> u64 {
    // `(value << 1) ^ (value >> 63)` in wrapping arithmetic: shift on the
    // sign-extended value, xor with all-ones for negatives.
    ((value << 1) ^ (value >> 63)) as u64
}

/// ZigZag decode.
fn zigzag_decode(value: u64) -> i64 {
    ((value >> 1) as i64) ^ -((value & 1) as i64)
}

/// A cursor over the blob being parsed.
struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum ValueKind {
    /// Fixed-size value of `n` bytes (bool/int8/uint8/float/double).
    Fixed(usize),
    /// Varint-encoded integer of `type_id` (shift = zigzag for signed).
    Varint { type_id: u8 },
    /// Varint byte-length followed by that many bytes.
    Bytes { wide: bool },
    /// Nested struct: parsed recursively until `BT_STOP`.
    Struct,
    /// List/set of a Bond element type.
    List { element_type: u8, is_set: bool },
    /// Map with key/value Bond types.
    Map { key_type: u8, value_type: u8 },
}

impl<'a> Reader<'a> {
    fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    fn read_byte(&mut self) -> Result<u8, NightLightError> {
        let byte = *self.data.get(self.pos).ok_or(NightLightError::Truncated)?;
        self.pos += 1;
        Ok(byte)
    }

    fn read_bytes(&mut self, count: usize) -> Result<&'a [u8], NightLightError> {
        if self.remaining() < count {
            return Err(NightLightError::Truncated);
        }
        let slice = &self.data[self.pos..self.pos + count];
        self.pos += count;
        Ok(slice)
    }

    fn read_varint(&mut self) -> Result<u64, NightLightError> {
        let mut result: u64 = 0;
        let mut shift: u32 = 0;
        loop {
            let byte = self.read_byte()?;
            if shift >= 64 || (shift == 63 && byte > 1) {
                return Err(NightLightError::VarintOverflow);
            }
            result |= u64::from(byte & 0x7F) << shift;
            if byte < 0x80 {
                return Ok(result);
            }
            shift += 7;
        }
    }

    /// Decodes a field header: absolute field id + type id.
    fn read_field_header(&mut self) -> Result<(u32, u8), NightLightError> {
        let first = self.read_byte()?;
        let (id_bits, type_id) = (first >> 5, first & 0x1F);
        match id_bits {
            0..=5 => Ok((u32::from(id_bits), type_id)),
            6 => Ok((u32::from(self.read_byte()?), type_id)),
            7 => {
                let bytes = self.read_bytes(2)?;
                Ok((u32::from(u16::from_le_bytes([bytes[0], bytes[1]])), type_id))
            }
            _ => unreachable!("id_bits is 3 bits"),
        }
    }

    /// Encodes a field header.
    fn write_field_header(out: &mut Vec<u8>, id: u32, type_id: u8) {
        let type_part = type_id & 0x1F;
        if id <= 5 {
            out.push(((id as u8) << 5) | type_part);
        } else if id <= u32::from(u8::MAX) {
            out.push(0xC0 | type_part);
            out.push(id as u8);
        } else {
            out.push(0xE0 | type_part);
            out.extend_from_slice(&(id as u16).to_le_bytes());
        }
    }

    /// Skips one field value (validating bounds + nesting depth as it goes).
    fn skip_value(&mut self, type_id: u8) -> Result<(), NightLightError> {
        self.skip_value_depth(type_id, 0)
    }

    fn skip_value_depth(&mut self, type_id: u8, depth: usize) -> Result<(), NightLightError> {
        const MAX_BOND_DEPTH: usize = 32;
        if depth > MAX_BOND_DEPTH {
            return Err(NightLightError::UnsupportedEnvelope);
        }
        let kind = match type_id {
            BT_BOOL | BT_UINT8 | BT_INT8 => ValueKind::Fixed(1),
            BT_FLOAT => ValueKind::Fixed(4),
            BT_DOUBLE => ValueKind::Fixed(8),
            BT_UINT16 | BT_UINT32 | BT_UINT64 | BT_INT16 | BT_INT32 | BT_INT64 => {
                ValueKind::Varint { type_id }
            }
            BT_STRING => ValueKind::Bytes { wide: false },
            BT_WSTRING => ValueKind::Bytes { wide: true },
            BT_STRUCT => ValueKind::Struct,
            BT_LIST => {
                let element = self.read_byte()? & 0x1F;
                ValueKind::List {
                    element_type: element,
                    is_set: false,
                }
            }
            BT_SET => {
                let element = self.read_byte()? & 0x1F;
                ValueKind::List {
                    element_type: element,
                    is_set: true,
                }
            }
            BT_MAP => {
                let key = self.read_byte()? & 0x1F;
                let value = self.read_byte()? & 0x1F;
                ValueKind::Map {
                    key_type: key,
                    value_type: value,
                }
            }
            BT_STOP => return Err(NightLightError::UnexpectedStop),
            other => return Err(NightLightError::UnknownType(other)),
        };
        self.skip_kind(&kind, depth + 1)
    }

    fn skip_kind(&mut self, kind: &ValueKind, depth: usize) -> Result<(), NightLightError> {
        match kind {
            ValueKind::Fixed(count) => {
                self.read_bytes(*count)?;
                Ok(())
            }
            ValueKind::Varint { .. } => {
                self.read_varint()?;
                Ok(())
            }
            ValueKind::Bytes { wide } => {
                let len = usize::try_from(self.read_varint()?)
                    .map_err(|_| NightLightError::CountOverflow)?;
                let bytes = if *wide { len.checked_mul(2) } else { Some(len) }
                    .ok_or(NightLightError::CountOverflow)?;
                self.read_bytes(bytes)?;
                Ok(())
            }
            ValueKind::Struct => loop {
                let byte = self.read_byte()?;
                if byte == BT_STOP {
                    return Ok(());
                }
                self.pos -= 1; // re-read as a field header
                let (_, type_id) = self.read_field_header()?;
                self.skip_value_depth(type_id, depth)?;
            },
            ValueKind::List {
                element_type,
                is_set: _,
            } => {
                let count = usize::try_from(self.read_varint()?)
                    .map_err(|_| NightLightError::CountOverflow)?;
                for _ in 0..count {
                    self.skip_value_depth(*element_type, depth)?;
                }
                Ok(())
            }
            ValueKind::Map {
                key_type,
                value_type,
            } => {
                let count = usize::try_from(self.read_varint()?)
                    .map_err(|_| NightLightError::CountOverflow)?;
                for _ in 0..count {
                    self.skip_value_depth(*key_type, depth)?;
                    self.skip_value_depth(*value_type, depth)?;
                }
                Ok(())
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Error type (public: callers must not see panics for malformed blobs).
// ---------------------------------------------------------------------------

/// Why a CloudStore `Data` blob could not be parsed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NightLightError {
    /// Blob ended in the middle of a value or a structure.
    Truncated,
    /// The CB v1 magic/version header was missing or wrong.
    BadMagic,
    /// The envelope used a field shape this parser does not rewrite.
    UnsupportedEnvelope,
    /// Trailing bytes after the outer struct's `BT_STOP`.
    TrailingBytes,
    /// An unknown Bond type id was encountered.
    UnknownType(u8),
    /// `BT_STOP` appeared where a field value was expected.
    UnexpectedStop,
    /// A varint exceeded 64 bits.
    VarintOverflow,
    /// A byte-count was too large for `usize` / the remaining blob.
    CountOverflow,
}

impl fmt::Display for NightLightError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => write!(f, "night light blob is truncated"),
            Self::BadMagic => write!(f, "night light blob has no CB v1 header"),
            Self::UnsupportedEnvelope => {
                write!(f, "night light envelope shape is not understood")
            }
            Self::TrailingBytes => {
                write!(f, "night light blob has trailing bytes")
            }
            Self::UnknownType(type_id) => {
                write!(f, "night light blob uses unknown Bond type {type_id}")
            }
            Self::UnexpectedStop => {
                write!(f, "night light blob stopped early")
            }
            Self::VarintOverflow => write!(f, "night light varint overflow"),
            Self::CountOverflow => write!(f, "night light count overflow"),
        }
    }
}

impl std::error::Error for NightLightError {}

impl From<NightLightError> for std::io::Error {
    fn from(error: NightLightError) -> Self {
        std::io::Error::new(std::io::ErrorKind::InvalidData, error)
    }
}

// ---------------------------------------------------------------------------
// Parsed state + writer (pure).
// ---------------------------------------------------------------------------

/// Decoded Night Light state (inner payload) plus the envelope timestamp.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NightLightState {
    /// `true` when field 0 is present (Night Light is on now).
    pub on: bool,
    /// Field 10 (`1` = manual, `0` = scheduled).
    pub cause: i32,
    /// Field 20: FILETIME of the last on/off change.
    pub last_change_filetime: u64,
    /// Field 30 (absent means `true`).
    pub usable: bool,
    /// Outer envelope last-modified time (Unix seconds).
    pub modified_unix: u64,
}

/// FILETIMEs since 1601-01-01 vs Unix seconds.
const FILETIME_EPOCH_OFFSET_UNIX: u64 = 11_644_473_600;

/// Converts Unix seconds to a FILETIME (100 ns since 1601-01-01 UTC).
pub fn unix_to_filetime(unix_seconds: u64) -> u64 {
    unix_seconds
        .saturating_add(FILETIME_EPOCH_OFFSET_UNIX)
        .saturating_mul(10_000_000)
}

/// Converts a FILETIME back to Unix seconds (best effort; pre-1970
/// values clamp to 0).
pub fn filetime_to_unix(filetime: u64) -> u64 {
    (filetime / 10_000_000).saturating_sub(FILETIME_EPOCH_OFFSET_UNIX)
}

/// Envelope splice points: byte ranges replaced when the payload changes.
#[derive(Clone, Debug, PartialEq, Eq)]
struct EnvelopeLayout {
    timestamp_range: std::ops::Range<usize>,
    count_range: std::ops::Range<usize>,
    payload_range: std::ops::Range<usize>,
}

/// One inner field as raw bytes (preserved verbatim when rewritten).
#[derive(Clone, Debug, PartialEq, Eq)]
struct RawField {
    id: u32,
    raw: Vec<u8>,
}

/// A fully parsed blob: decoded state + everything needed to re-encode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedBlob {
    /// Decoded state.
    pub state: NightLightState,
    layout: EnvelopeLayout,
    /// Inner payload fields (unknown ids preserved raw).
    inner_fields: Vec<RawField>,
}

/// Walks the outer envelope and returns its splice points.
///
/// The expected envelope (see module docs) is:
/// `CB_MAGIC, field0 struct { field0 bool, STOP }, field1 struct {
/// field0 uint64 timestamp, field1 struct { field1 list<int8> payload,
/// STOP }, STOP }, STOP`. Any other shape is rejected: this writer only
/// understands the shape Windows 11 writes, and refusing is safer than
/// corrupting a future build's layout.
fn parse_envelope(reader: &mut Reader<'_>) -> Result<EnvelopeLayout, NightLightError> {
    let magic = reader.read_bytes(4)?;
    if magic != CB_MAGIC {
        return Err(NightLightError::BadMagic);
    }
    // Field 0: BT_STRUCT (metadata).
    let (id, type_id) = reader.read_field_header()?;
    if id != 0 || type_id != BT_STRUCT {
        return Err(NightLightError::UnsupportedEnvelope);
    }
    let (id, type_id) = reader.read_field_header()?;
    if id != 0 || type_id != BT_BOOL {
        return Err(NightLightError::UnsupportedEnvelope);
    }
    reader.read_bytes(1)?;
    if reader.read_byte()? != BT_STOP {
        return Err(NightLightError::UnsupportedEnvelope);
    }
    // Field 1: BT_STRUCT (payload container).
    let (id, type_id) = reader.read_field_header()?;
    if id != 1 || type_id != BT_STRUCT {
        return Err(NightLightError::UnsupportedEnvelope);
    }
    // Field 0: BT_UINT64 (timestamp).
    let (id, type_id) = reader.read_field_header()?;
    if id != 0 || type_id != BT_UINT64 {
        return Err(NightLightError::UnsupportedEnvelope);
    }
    let timestamp_start = reader.pos;
    reader.read_varint()?;
    let timestamp_range = timestamp_start..reader.pos;
    // Field 1: BT_STRUCT (data wrapper) { field 1: BT_LIST(int8) payload }.
    let (id, type_id) = reader.read_field_header()?;
    if id != 1 || type_id != BT_STRUCT {
        return Err(NightLightError::UnsupportedEnvelope);
    }
    let (id, type_id) = reader.read_field_header()?;
    if id != 1 || type_id != BT_LIST {
        return Err(NightLightError::UnsupportedEnvelope);
    }
    let element = reader.read_byte()? & 0x1F;
    if element != BT_INT8 {
        return Err(NightLightError::UnsupportedEnvelope);
    }
    let count_start = reader.pos;
    let count = reader.read_varint()?;
    let count_range = count_start..reader.pos;
    let payload_start = reader.pos;
    let payload_len = usize::try_from(count).map_err(|_| NightLightError::CountOverflow)?;
    reader.read_bytes(payload_len)?;
    let payload_range = payload_start..reader.pos;
    // Three BT_STOPs close data wrapper, payload container, outer struct.
    for _ in 0..3 {
        if reader.read_byte()? != BT_STOP {
            return Err(NightLightError::UnsupportedEnvelope);
        }
    }
    if reader.pos != reader.data.len() {
        return Err(NightLightError::TrailingBytes);
    }
    Ok(EnvelopeLayout {
        timestamp_range,
        count_range,
        payload_range,
    })
}

/// Parses the inner payload struct inside `payload`, collecting fields.
fn parse_inner(payload: &[u8]) -> Result<Vec<RawField>, NightLightError> {
    let mut reader = Reader {
        data: payload,
        pos: 0,
    };
    if reader.read_bytes(4)? != CB_MAGIC {
        return Err(NightLightError::BadMagic);
    }
    let mut fields = Vec::new();
    loop {
        let start = reader.pos;
        // peek: STOP ends the struct (and must be the last byte).
        match reader.data.get(reader.pos).copied() {
            Some(BT_STOP) => {
                reader.pos += 1;
                break;
            }
            Some(_) => {}
            None => return Err(NightLightError::Truncated),
        }
        let (id, type_id) = reader.read_field_header()?;
        reader.skip_value(type_id)?;
        fields.push(RawField {
            id,
            raw: payload[start..reader.pos].to_vec(),
        });
    }
    if reader.pos != payload.len() {
        return Err(NightLightError::TrailingBytes);
    }
    Ok(fields)
}

/// Decodes one inner `BT_INT32` field value out of its raw bytes.
fn decode_int32(raw: &[u8]) -> Result<i32, NightLightError> {
    let mut reader = Reader { data: raw, pos: 0 };
    let (_, type_id) = reader.read_field_header()?;
    if type_id != BT_INT32 {
        return Err(NightLightError::UnsupportedEnvelope);
    }
    let value = zigzag_decode(reader.read_varint()?);
    i32::try_from(value).map_err(|_| NightLightError::CountOverflow)
}

/// Decodes one inner `BT_UINT64` field value out of its raw bytes.
fn decode_uint64(raw: &[u8]) -> Result<u64, NightLightError> {
    let mut reader = Reader { data: raw, pos: 0 };
    let (_, type_id) = reader.read_field_header()?;
    if type_id != BT_UINT64 {
        return Err(NightLightError::UnsupportedEnvelope);
    }
    reader.read_varint()
}

/// Decodes one inner `BT_BOOL` field value out of its raw bytes.
fn decode_bool(raw: &[u8]) -> Result<bool, NightLightError> {
    let mut reader = Reader { data: raw, pos: 0 };
    let (_, type_id) = reader.read_field_header()?;
    if type_id != BT_BOOL {
        return Err(NightLightError::UnsupportedEnvelope);
    }
    Ok(reader.read_byte()? != 0)
}

/// Decodes the inner state fields into [`NightLightState`] (without the
/// envelope timestamp, which [`parse_blob`] fills in).
fn decode_state(fields: &[RawField]) -> Result<NightLightState, NightLightError> {
    let mut state = NightLightState {
        on: false,
        cause: 0,
        last_change_filetime: 0,
        usable: true,
        modified_unix: 0,
    };
    for field in fields {
        match field.id {
            0 => {
                // Field 0 present means "on now"; its value is 0.
                state.on = true;
            }
            10 => state.cause = decode_int32(&field.raw)?,
            20 => state.last_change_filetime = decode_uint64(&field.raw)?,
            30 => state.usable = decode_bool(&field.raw)?,
            _ => {}
        }
    }
    Ok(state)
}

/// Parses a full CloudStore `Data` blob into its state and splice points.
///
/// Returns [`NightLightError`] for any malformed or unsupported blob —
/// never panics.
pub fn parse_blob(data: &[u8]) -> Result<ParsedBlob, NightLightError> {
    let mut reader = Reader { data, pos: 0 };
    let layout = parse_envelope(&mut reader)?;
    let payload = data[layout.payload_range.clone()].to_vec();
    let mut state = decode_state(&parse_inner(&payload)?)?;
    let mut timestamp_reader = Reader {
        data: &data[layout.timestamp_range.clone()],
        pos: 0,
    };
    state.modified_unix = timestamp_reader.read_varint()?;
    Ok(ParsedBlob {
        state,
        inner_fields: parse_inner(&payload)?,
        layout,
    })
}

/// Whether the blob says Night Light is currently on.
pub fn is_on(data: &[u8]) -> Result<bool, NightLightError> {
    parse_blob(data).map(|parsed| parsed.state.on)
}

/// Builds a fresh inner payload for `on` (field 0 set/cleared, manual
/// cause, current FILETIME) while preserving unknown fields and field
/// 30 (`usable`).
fn encode_inner(fields: &[RawField], on: bool, now_filetime: u64) -> Vec<u8> {
    let mut preserved: Vec<RawField> = fields
        .iter()
        .filter(|field| !matches!(field.id, 0 | 10 | 20))
        .cloned()
        .collect();
    let mut out = CB_MAGIC.to_vec();
    if on {
        // Field 0, BT_INT32, value 0 -> header 0x10, varint(0) = 0x00.
        Reader::write_field_header(&mut out, 0, BT_INT32);
        write_varint(zigzag_encode(0), &mut out);
    }
    // Field 10 (manual cause 1): header D0 0A, zigzag(1)=2 -> 0x02.
    Reader::write_field_header(&mut out, 10, BT_INT32);
    write_varint(zigzag_encode(1), &mut out);
    // Field 20 (FILETIME).
    Reader::write_field_header(&mut out, 20, BT_UINT64);
    write_varint(now_filetime, &mut out);
    preserved.sort_by_key(|field| field.id);
    for field in preserved {
        out.extend_from_slice(&field.raw);
    }
    out.push(BT_STOP);
    out
}

/// Sets the on/off state and returns the rewritten blob.
///
/// `now_unix_seconds` stamps the envelope
/// (`max(now, previous + 2)`); `now_filetime` stamps field 20. Unknown
/// fields are preserved, unknown shapes are rejected.
pub fn set_state_blob(
    data: &[u8],
    on: bool,
    now_unix_seconds: u64,
    now_filetime: u64,
) -> Result<Vec<u8>, NightLightError> {
    let parsed = parse_blob(data)?;
    let bumped = parsed
        .state
        .modified_unix
        .checked_add(2)
        .ok_or(NightLightError::CountOverflow)?;
    let modified = now_unix_seconds.max(bumped);
    let payload = encode_inner(&parsed.inner_fields, on, now_filetime);
    let mut timestamp = Vec::new();
    write_varint(modified, &mut timestamp);
    let mut count = Vec::new();
    write_varint(
        u64::try_from(payload.len()).map_err(|_| NightLightError::CountOverflow)?,
        &mut count,
    );
    let mut out = Vec::with_capacity(
        data.len()
            - parsed.layout.timestamp_range.len()
            - parsed.layout.count_range.len()
            - parsed.layout.payload_range.len()
            + timestamp.len()
            + count.len()
            + payload.len(),
    );
    out.extend_from_slice(&data[..parsed.layout.timestamp_range.start]);
    out.extend_from_slice(&timestamp);
    out.extend_from_slice(
        &data[parsed.layout.timestamp_range.end..parsed.layout.count_range.start],
    );
    out.extend_from_slice(&count);
    out.extend_from_slice(&data[parsed.layout.count_range.end..parsed.layout.payload_range.start]);
    out.extend_from_slice(&payload);
    out.extend_from_slice(&data[parsed.layout.payload_range.end..]);
    Ok(out)
}

/// Toggles the on/off state and returns the rewritten blob.
pub fn toggle_state_blob(
    data: &[u8],
    now_unix_seconds: u64,
    now_filetime: u64,
) -> Result<Vec<u8>, NightLightError> {
    let on = !is_on(data)?;
    set_state_blob(data, on, now_unix_seconds, now_filetime)
}

/// Synthesizes a default blob (fresh install, no existing value).
///
/// The shape mirrors what Windows writes for a state value with no
/// unknown fields: metadata `field0 bool true`, timestamp, and an inner
/// payload with only the on/off + cause + FILETIME fields.
pub fn synthesize_blob(on: bool, modified_unix: u64, now_filetime: u64) -> Vec<u8> {
    let payload = encode_inner(&[], on, now_filetime);
    let mut out = CB_MAGIC.to_vec();
    // Field 0 struct (metadata): field 0 bool true, STOP.
    Reader::write_field_header(&mut out, 0, BT_STRUCT);
    Reader::write_field_header(&mut out, 0, BT_BOOL);
    out.push(1);
    out.push(BT_STOP);
    // Field 1 struct (payload container): timestamp + data wrapper.
    Reader::write_field_header(&mut out, 1, BT_STRUCT);
    Reader::write_field_header(&mut out, 0, BT_UINT64);
    write_varint(modified_unix, &mut out);
    Reader::write_field_header(&mut out, 1, BT_STRUCT);
    // Field 1 list<int8> payload.
    Reader::write_field_header(&mut out, 1, BT_LIST);
    out.push(BT_INT8);
    write_varint(
        u64::try_from(payload.len()).expect("payload fits in u64"),
        &mut out,
    );
    out.extend_from_slice(&payload);
    out.push(BT_STOP); // data wrapper
    out.push(BT_STOP); // payload container
    out.push(BT_STOP); // outer struct
    out
}

// ---------------------------------------------------------------------------
// Native HKCU read/write (Windows, gated by the caller in `exec`).
// ---------------------------------------------------------------------------

/// HKCU subkey holding the Night Light state `Data` value.
pub const STATE_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\CloudStore\Store\DefaultAccount\Current\default$windows.data.bluelightreduction.bluelightreductionstate\windows.data.bluelightreduction.bluelightreductionstate";

#[cfg(not(windows))]
fn unsupported() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::Unsupported, "Windows only")
}

/// Current Unix time in whole seconds (for envelope timestamps).
fn now_unix_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

/// Reads the raw state `Data` blob, or `None` when the value does not
/// exist yet (fresh profile).
#[cfg(windows)]
pub fn read_state_blob() -> std::io::Result<Option<Vec<u8>>> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE,
        REG_BINARY, REG_VALUE_TYPE,
    };
    let subkey: Vec<u16> = STATE_SUBKEY
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut key = HKEY::default();
    // SAFETY: `subkey` is NUL-terminated and alive for the call; `key`
    // is valid out-storage for the opened key.
    let opened = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            None,
            KEY_QUERY_VALUE,
            &mut key,
        )
    };
    if opened == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if opened.0 != 0 {
        return Err(std::io::Error::other(format!(
            "opening Night Light registry key failed: {}",
            opened.0
        )));
    }
    struct KeyClose(HKEY);
    impl Drop for KeyClose {
        fn drop(&mut self) {
            // SAFETY: `self.0` was opened by RegOpenKeyExW and is closed once here.
            unsafe {
                let _ = RegCloseKey(self.0);
            }
        }
    }
    let _close = KeyClose(key);
    let name: Vec<u16> = "Data".encode_utf16().chain(std::iter::once(0)).collect();
    let mut value_type = REG_VALUE_TYPE(0);
    let mut len: u32 = 0;
    // SAFETY: `key` is open, `name` is NUL-terminated and alive; out pointers valid.
    let queried = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(name.as_ptr()),
            None,
            Some(&mut value_type as *mut REG_VALUE_TYPE),
            None,
            Some(&mut len as *mut u32),
        )
    };
    if queried == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if queried.0 != 0 {
        return Err(std::io::Error::other(format!(
            "querying Night Light Data value size failed: {}",
            queried.0
        )));
    }
    if value_type != REG_BINARY {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "Night Light Data value has unexpected registry type {}",
                value_type.0
            ),
        ));
    }
    if len == 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "Night Light Data value is empty",
        ));
    }
    let mut buffer = vec![0u8; len as usize];
    let mut read_len = len;
    let mut read_type = REG_VALUE_TYPE(0);
    // SAFETY: `buffer` is `len` bytes of valid out-storage.
    let read = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(name.as_ptr()),
            None,
            Some(&mut read_type as *mut REG_VALUE_TYPE),
            Some(buffer.as_mut_ptr()),
            Some(&mut read_len as *mut u32),
        )
    };
    if read.0 != 0 {
        return Err(std::io::Error::other(format!(
            "reading Night Light state failed: {}",
            read.0
        )));
    }
    if read_type != REG_BINARY {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "Night Light Data type changed during read",
        ));
    }
    buffer.truncate(read_len as usize);
    Ok(Some(buffer))
}

#[cfg(not(windows))]
pub fn read_state_blob() -> std::io::Result<Option<Vec<u8>>> {
    Err(unsupported())
}

/// Writes the raw state `Data` blob (creates the key if needed).
#[cfg(windows)]
pub fn write_state_blob(blob: &[u8]) -> std::io::Result<()> {
    if zug_platform::skip_if_dry_run(
        "RegSetValueExW",
        format!(
            "subkey=CloudStore\\...\\BlueLightReductionState len={}",
            blob.len()
        ),
    ) {
        return Ok(());
    }
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, REG_BINARY,
    };
    let subkey: Vec<u16> = STATE_SUBKEY
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut key = HKEY::default();
    // SAFETY: `subkey` is NUL-terminated and alive; `key` is valid
    // out-storage for the created key.
    unsafe { RegCreateKeyW(HKEY_CURRENT_USER, PCWSTR(subkey.as_ptr()), &mut key) }
        .ok()
        .map_err(std::io::Error::other)?;
    let name: Vec<u16> = "Data".encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `key` is open, `name` is NUL-terminated and alive, and
    // `blob` is the exact REG_BINARY payload.
    let result =
        unsafe { RegSetValueExW(key, PCWSTR(name.as_ptr()), None, REG_BINARY, Some(blob)) };
    // SAFETY: `key` was returned by RegCreateKeyW, closed exactly once.
    unsafe {
        let _ = RegCloseKey(key);
    }
    result.ok().map_err(std::io::Error::other)
}

#[cfg(not(windows))]
pub fn write_state_blob(_blob: &[u8]) -> std::io::Result<()> {
    Err(unsupported())
}

/// Toggles Night Light, returning the new on/off state.
///
/// A missing value is treated as "off" and a fresh default blob is
/// written; a malformed existing value is an error (never overwritten).
#[cfg(windows)]
pub fn toggle_night_light_native() -> std::io::Result<bool> {
    if zug_platform::skip_if_dry_run(
        "RegSetValueExW",
        "CloudStore BlueLightReductionState toggle (dry-run)",
    ) {
        return Ok(true);
    }
    let now = now_unix_seconds();
    let now_filetime = unix_to_filetime(now);
    let next_on = match read_state_blob()? {
        Some(blob) => {
            let updated = toggle_state_blob(&blob, now, now_filetime)?;
            write_state_blob(&updated)?;
            parse_blob(&updated).map(|parsed| parsed.state.on)?
        }
        None => {
            write_state_blob(&synthesize_blob(true, now, now_filetime))?;
            true
        }
    };
    Ok(next_on)
}

#[cfg(not(windows))]
pub fn toggle_night_light_native() -> std::io::Result<bool> {
    Err(unsupported())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODIFIED: u64 = 1_742_540_908;
    const FILETIME: u64 = 134_189_894_679_678_896;

    /// The documented "off, manual" inner payload example (see module
    /// docs): `43 42 01 00 D0 0A 02 C6 14 <FILETIME varint> 00`.
    fn off_payload() -> Vec<u8> {
        let mut payload = CB_MAGIC.to_vec();
        payload.extend_from_slice(&[0xD0, 0x0A, 0x02]);
        Reader::write_field_header(&mut payload, 20, BT_UINT64);
        write_varint(FILETIME, &mut payload);
        payload.push(BT_STOP);
        payload
    }

    fn envelope(payload: &[u8], modified: u64) -> Vec<u8> {
        let mut out = synthesize_like(&[], modified);
        // Rebuild: take the synthesized envelope and swap its payload by
        // re-splicing with the given payload (timestamps preserved).
        let keep = parse_blob(&out).expect("synthesized blob parses");
        let _ = keep;
        // Simpler: re-encode from scratch with the given payload.
        out.truncate(4);
        out.extend_from_slice(&[0x0A, 0x02, 0x01, 0x00, 0x2A, 0x06]);
        write_varint(modified, &mut out);
        out.extend_from_slice(&[0x2A, 0x2B, 0x0E]);
        write_varint(
            u64::try_from(payload.len()).expect("payload fits"),
            &mut out,
        );
        out.extend_from_slice(payload);
        out.extend_from_slice(&[BT_STOP, BT_STOP, BT_STOP]);
        out
    }

    fn synthesize_like(_unused: &[u8], modified: u64) -> Vec<u8> {
        synthesize_blob(false, modified, FILETIME)
    }

    fn on_payload() -> Vec<u8> {
        let mut payload = CB_MAGIC.to_vec();
        payload.extend_from_slice(&[0x10, 0x00]); // field 0 int32 = 0 (on)
        payload.extend_from_slice(&[0xD0, 0x0A, 0x02]);
        Reader::write_field_header(&mut payload, 20, BT_UINT64);
        write_varint(FILETIME, &mut payload);
        payload.push(BT_STOP);
        payload
    }

    #[test]
    fn parses_documented_off_blob() {
        let blob = envelope(&off_payload(), MODIFIED);
        let parsed = parse_blob(&blob).expect("documented off blob parses");
        assert!(!parsed.state.on);
        assert_eq!(parsed.state.cause, 1);
        assert_eq!(parsed.state.last_change_filetime, FILETIME);
        assert!(parsed.state.usable);
        assert_eq!(parsed.state.modified_unix, MODIFIED);
        assert_eq!(is_on(&blob), Ok(false));
    }

    #[test]
    fn parses_documented_on_blob() {
        let blob = envelope(&on_payload(), MODIFIED);
        assert_eq!(is_on(&blob), Ok(true));
        let parsed = parse_blob(&blob).expect("documented on blob parses");
        assert!(parsed.state.on);
        assert_eq!(parsed.state.cause, 1);
    }

    #[test]
    fn toggle_round_trips_and_advances_timestamp() {
        let off = envelope(&off_payload(), MODIFIED);
        let now = MODIFIED + 100;
        let on_blob = toggle_state_blob(&off, now, unix_to_filetime(now)).expect("toggle");
        let parsed = parse_blob(&on_blob).expect("toggled blob parses");
        assert!(parsed.state.on);
        assert_eq!(parsed.state.cause, 1);
        assert_eq!(parsed.state.last_change_filetime, unix_to_filetime(now));
        assert_eq!(parsed.state.modified_unix, now);
        // Toggle back: the second toggle must restore "off" (field 0
        // removed, not set to 1).
        let off_blob =
            toggle_state_blob(&on_blob, now + 10, unix_to_filetime(now + 10)).expect("toggle back");
        assert_eq!(is_on(&off_blob), Ok(false));
        let reparsed = parse_blob(&off_blob).expect("reparsed");
        assert_eq!(reparsed.state.modified_unix, now + 10);
        assert_eq!(
            reparsed.state.last_change_filetime,
            unix_to_filetime(now + 10)
        );
    }

    #[test]
    fn timestamp_never_goes_backwards() {
        let off = envelope(&off_payload(), MODIFIED);
        // Clock behind the stored timestamp: writer stamps prev + 2.
        let blob = toggle_state_blob(&off, MODIFIED - 50, FILETIME).expect("toggle");
        assert_eq!(
            parse_blob(&blob).expect("parses").state.modified_unix,
            MODIFIED + 2
        );
    }

    #[test]
    fn preserves_usable_and_unknown_fields() {
        // Inner payload: on (field 0), cause 1, FILETIME, usable=false
        // (field 30 bool false), plus unknown field 99 uint8 raw 0xAB.
        let mut payload = CB_MAGIC.to_vec();
        payload.extend_from_slice(&[0x10, 0x00]);
        payload.extend_from_slice(&[0xD0, 0x0A, 0x02]);
        Reader::write_field_header(&mut payload, 20, BT_UINT64);
        write_varint(FILETIME, &mut payload);
        Reader::write_field_header(&mut payload, 30, BT_BOOL);
        payload.push(0);
        // Unknown field 99 (uint8): header C3 63, value 0xAB.
        payload.extend_from_slice(&[0xC3, 99, 0xAB]);
        payload.push(BT_STOP);
        let blob = envelope(&payload, MODIFIED);
        assert!(!parse_blob(&blob).expect("parses").state.usable);
        let toggled = toggle_state_blob(&blob, MODIFIED + 5, FILETIME).expect("toggle");
        let reparsed = parse_blob(&toggled).expect("reparses");
        assert!(!reparsed.state.usable, "field 30 must survive");
        assert!(
            reparsed.inner_fields.iter().any(|field| field.id == 99),
            "unknown field 99 must survive: {:?}",
            reparsed.inner_fields
        );
    }

    #[test]
    fn malformed_blobs_are_errors_not_panics() {
        for bad in [
            Vec::new(),
            vec![0x43, 0x42],
            vec![0x00, 0x00, 0x01, 0x00],
            vec![0x43, 0x42, 0x01, 0x00, 0xFF],
        ] {
            assert!(parse_blob(&bad).is_err(), "must reject {bad:?}");
            assert!(toggle_state_blob(&bad, 1, 1).is_err());
        }
        // Truncated on-payload.
        let mut truncated = envelope(&on_payload(), MODIFIED);
        truncated.pop();
        assert!(parse_blob(&truncated).is_err());
        // Trailing bytes after the outer STOP.
        let mut trailing = envelope(&off_payload(), MODIFIED);
        trailing.push(0x00);
        assert_eq!(parse_blob(&trailing), Err(NightLightError::TrailingBytes));
    }

    #[test]
    fn synthesized_blob_parses_and_toggles() {
        let off = synthesize_blob(false, MODIFIED, FILETIME);
        assert_eq!(is_on(&off), Ok(false));
        let on = synthesize_blob(true, MODIFIED, FILETIME);
        assert_eq!(is_on(&on), Ok(true));
        let toggled = toggle_state_blob(&off, MODIFIED + 1, FILETIME).expect("toggle");
        assert_eq!(is_on(&toggled), Ok(true));
    }

    #[test]
    fn filetime_conversion_matches_documented_epoch() {
        assert_eq!(unix_to_filetime(0), 116_444_736_000_000_000);
        assert_eq!(filetime_to_unix(116_444_736_000_000_000), 0);
        assert_eq!(filetime_to_unix(FILETIME), 1_774_515_867);
        for unix in [0u64, 1_000_000_000, MODIFIED] {
            assert_eq!(filetime_to_unix(unix_to_filetime(unix)), unix);
        }
        // saturating: never panics at the extremes.
        let _ = unix_to_filetime(u64::MAX);
        let _ = filetime_to_unix(0);
    }
}
