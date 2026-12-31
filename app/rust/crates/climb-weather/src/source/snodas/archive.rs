use super::{SnodasHeader, SnodasRaster};
use climb_contracts::cache::Sha256 as ContractSha256;
use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};
use std::{
    cell::{Cell, RefCell},
    io::{self, Read},
    rc::Rc,
};
use thiserror::Error;

pub const G02158_V1_ROWS: usize = 3_351;
pub const G02158_V1_COLUMNS: usize = 6_935;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SnodasVariable {
    SnowDepth,
    SnowWaterEquivalent,
}

impl SnodasVariable {
    const fn product_code(self) -> &'static str {
        match self {
            Self::SnowDepth => "ssmv11036",
            Self::SnowWaterEquivalent => "ssmv11034",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DecoderLimits {
    pub archive_bytes: usize,
    pub entries: usize,
    pub header_bytes: usize,
    pub compressed_member_bytes: usize,
    pub decoded_raster_bytes: usize,
    pub rows: usize,
    pub columns: usize,
}

impl Default for DecoderLimits {
    fn default() -> Self {
        Self {
            archive_bytes: 64 * 1024 * 1024,
            entries: 64,
            header_bytes: 64 * 1024,
            compressed_member_bytes: 48 * 1024 * 1024,
            decoded_raster_bytes: 64 * 1024 * 1024,
            rows: 4_000,
            columns: 8_000,
        }
    }
}

#[derive(Debug, Error, Eq, PartialEq)]
pub enum SnodasError {
    #[error("SNODAS archive exceeds its byte bound")]
    ArchiveTooLarge,
    #[error("SNODAS archive is corrupt or truncated")]
    CorruptArchive,
    #[error("SNODAS archive has too many entries")]
    TooManyEntries,
    #[error("SNODAS archive entry path is unsafe")]
    UnsafeEntryPath,
    #[error("SNODAS header is missing, duplicated, or too large")]
    HeaderMember,
    #[error("SNODAS raster is missing, duplicated, or too large")]
    RasterMember,
    #[error("SNODAS header is invalid")]
    InvalidHeader,
    #[error("SNODAS dimensions are invalid or exceed bounds")]
    InvalidDimensions,
    #[error("SNODAS scale is invalid")]
    InvalidScale,
    #[error("SNODAS no-data mask is invalid")]
    InvalidMask,
    #[error("SNODAS product or version is unsupported")]
    UnsupportedProduct,
    #[error("SNODAS gzip member is corrupt or truncated")]
    CorruptGzip,
    #[error("SNODAS raster byte count does not match dimensions")]
    RasterByteCount,
    #[error("SNODAS scaled value is non-finite or implausible")]
    ImplausibleValue,
    #[error("SNODAS lookup is outside the fixed grid")]
    OutsideGrid,
}

#[derive(Clone, Copy, Debug)]
enum ExpectedGrid {
    G02158V1,
    Synthetic { rows: usize, columns: usize },
}

#[derive(Clone, Copy, Debug)]
pub struct SnodasDecoder {
    limits: DecoderLimits,
    expected_grid: ExpectedGrid,
}

impl Default for SnodasDecoder {
    fn default() -> Self {
        Self::new(DecoderLimits::default())
    }
}

impl SnodasDecoder {
    pub const fn new(limits: DecoderLimits) -> Self {
        Self {
            limits,
            expected_grid: ExpectedGrid::G02158V1,
        }
    }

    pub const fn for_synthetic_tests(limits: DecoderLimits, rows: usize, columns: usize) -> Self {
        Self {
            limits,
            expected_grid: ExpectedGrid::Synthetic { rows, columns },
        }
    }

    pub fn decode<R: Read>(&self, reader: R) -> Result<SnodasRaster, SnodasError> {
        self.decode_variable(reader, SnodasVariable::SnowDepth)
    }

    pub fn decode_variable<R: Read>(
        &self,
        reader: R,
        variable: SnodasVariable,
    ) -> Result<SnodasRaster, SnodasError> {
        let count = Rc::new(Cell::new(0usize));
        let hasher = Rc::new(RefCell::new(Sha256::new()));
        let bounded = HashingReader {
            inner: reader,
            maximum: self.limits.archive_bytes,
            count: Rc::clone(&count),
            hasher: Rc::clone(&hasher),
        };
        let mut archive = tar::Archive::new(bounded);
        let result = self.decode_entries(&mut archive, variable);
        if result.is_ok() {
            let mut bounded = archive.into_inner();
            io::copy(&mut bounded, &mut io::sink()).map_err(|_| {
                if count.get() > self.limits.archive_bytes {
                    SnodasError::ArchiveTooLarge
                } else {
                    SnodasError::CorruptArchive
                }
            })?;
        }
        if count.get() > self.limits.archive_bytes {
            return Err(SnodasError::ArchiveTooLarge);
        }
        let (header, values) = result?;
        let digest = hasher.borrow().clone().finalize();
        let checksum = ContractSha256::parse(format!("{digest:x}"))
            .map_err(|_| SnodasError::CorruptArchive)?;
        Ok(SnodasRaster::new(header, checksum, values))
    }

    fn decode_entries<R: Read>(
        &self,
        archive: &mut tar::Archive<R>,
        variable: SnodasVariable,
    ) -> Result<(SnodasHeader, Vec<i16>), SnodasError> {
        let entries = archive.entries().map_err(|_| SnodasError::CorruptArchive)?;
        let mut header = None;
        let mut values = None;
        let mut entry_count = 0usize;
        for entry in entries {
            entry_count = entry_count
                .checked_add(1)
                .ok_or(SnodasError::TooManyEntries)?;
            if entry_count > self.limits.entries {
                return Err(SnodasError::TooManyEntries);
            }
            let mut entry = entry.map_err(|_| SnodasError::CorruptArchive)?;
            let path = entry.path().map_err(|_| SnodasError::UnsafeEntryPath)?;
            if path.is_absolute()
                || path
                    .components()
                    .any(|component| !matches!(component, std::path::Component::Normal(_)))
            {
                return Err(SnodasError::UnsafeEntryPath);
            }
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or(SnodasError::UnsafeEntryPath)?
                .to_ascii_lowercase();
            if name.contains("ssmv") && !name.contains(variable.product_code()) {
                continue;
            }
            // NSIDC's G02158 archives carry the NOHRSC header as `.txt.gz`; `.hdr` is the
            // older name of the same text header.
            if name.ends_with(".hdr")
                || name.ends_with(".hdr.gz")
                || name.ends_with(".txt")
                || name.ends_with(".txt.gz")
            {
                if header.is_some() {
                    return Err(SnodasError::HeaderMember);
                }
                let bytes = if name.ends_with(".gz") {
                    decode_gzip_bounded(&mut entry, self.limits.header_bytes)?
                } else {
                    read_bounded(
                        &mut entry,
                        self.limits.header_bytes,
                        SnodasError::HeaderMember,
                    )?
                };
                header = Some(SnodasHeader::parse(&bytes)?);
            } else if name.ends_with(".dat.gz") {
                if values.is_some() || entry.size() > self.limits.compressed_member_bytes as u64 {
                    return Err(SnodasError::RasterMember);
                }
                let parsed = header.as_ref().ok_or(SnodasError::HeaderMember)?;
                self.validate_dimensions(parsed)?;
                values = Some(self.decode_raster(&mut entry, parsed)?);
            }
        }
        Ok((
            header.ok_or(SnodasError::HeaderMember)?,
            values.ok_or(SnodasError::RasterMember)?,
        ))
    }

    fn validate_dimensions(&self, header: &SnodasHeader) -> Result<(), SnodasError> {
        let (expected_rows, expected_columns) = match self.expected_grid {
            ExpectedGrid::G02158V1 => (G02158_V1_ROWS, G02158_V1_COLUMNS),
            ExpectedGrid::Synthetic { rows, columns } => (rows, columns),
        };
        if header.rows != expected_rows
            || header.columns != expected_columns
            || header.rows == 0
            || header.columns == 0
            || header.rows > self.limits.rows
            || header.columns > self.limits.columns
        {
            return Err(SnodasError::InvalidDimensions);
        }
        let bytes = header
            .rows
            .checked_mul(header.columns)
            .and_then(|cells| cells.checked_mul(2))
            .ok_or(SnodasError::InvalidDimensions)?;
        if bytes > self.limits.decoded_raster_bytes {
            return Err(SnodasError::InvalidDimensions);
        }
        Ok(())
    }

    fn decode_raster<R: Read>(
        &self,
        compressed: R,
        header: &SnodasHeader,
    ) -> Result<Vec<i16>, SnodasError> {
        let cells = header
            .rows
            .checked_mul(header.columns)
            .ok_or(SnodasError::InvalidDimensions)?;
        let expected_bytes = cells.checked_mul(2).ok_or(SnodasError::InvalidDimensions)?;
        let mut decoder = GzDecoder::new(
            compressed.take((self.limits.compressed_member_bytes as u64).saturating_add(1)),
        );
        let mut values = Vec::with_capacity(cells);
        let mut buffer = [0u8; 64 * 1024];
        let mut pending = None;
        let mut decoded_bytes = 0usize;
        loop {
            let read = decoder
                .read(&mut buffer)
                .map_err(|_| SnodasError::CorruptGzip)?;
            if read == 0 {
                break;
            }
            decoded_bytes = decoded_bytes
                .checked_add(read)
                .ok_or(SnodasError::RasterByteCount)?;
            if decoded_bytes > expected_bytes {
                return Err(SnodasError::RasterByteCount);
            }
            let mut start = 0usize;
            if let Some(first) = pending.take() {
                let raw = i16::from_be_bytes([first, buffer[0]]);
                validate_raw(raw, header)?;
                values.push(raw);
                start = 1;
            }
            let (pairs, remainder) = buffer[start..read].as_chunks::<2>();
            for pair in pairs {
                let raw = i16::from_be_bytes([pair[0], pair[1]]);
                validate_raw(raw, header)?;
                values.push(raw);
            }
            pending = remainder.first().copied();
        }
        if decoded_bytes != expected_bytes || pending.is_some() || values.len() != cells {
            return Err(SnodasError::RasterByteCount);
        }
        Ok(values)
    }
}

struct HashingReader<R> {
    inner: R,
    maximum: usize,
    count: Rc<Cell<usize>>,
    hasher: Rc<RefCell<Sha256>>,
}

impl<R: Read> Read for HashingReader<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.count.get() > self.maximum {
            return Err(io::Error::other("archive bound exceeded"));
        }
        let remaining = self
            .maximum
            .saturating_add(1)
            .saturating_sub(self.count.get());
        let read_limit = buffer.len().min(remaining);
        let read = self.inner.read(&mut buffer[..read_limit])?;
        self.count.set(self.count.get().saturating_add(read));
        self.hasher.borrow_mut().update(&buffer[..read]);
        if self.count.get() > self.maximum {
            return Err(io::Error::other("archive bound exceeded"));
        }
        Ok(read)
    }
}

fn validate_raw(raw: i16, header: &SnodasHeader) -> Result<(), SnodasError> {
    if raw != header.no_data {
        let value = f64::from(raw) * header.scale;
        if !value.is_finite() || !(0.0..=100_000.0).contains(&value) {
            return Err(SnodasError::ImplausibleValue);
        }
    }
    Ok(())
}

fn decode_gzip_bounded<R: Read>(reader: R, maximum: usize) -> Result<Vec<u8>, SnodasError> {
    let mut decoder = GzDecoder::new(reader);
    read_bounded(&mut decoder, maximum, SnodasError::HeaderMember).map_err(|error| {
        matches!(error, SnodasError::HeaderMember)
            .then_some(SnodasError::CorruptGzip)
            .unwrap_or(error)
    })
}

fn read_bounded<R: Read>(
    reader: &mut R,
    maximum: usize,
    error: SnodasError,
) -> Result<Vec<u8>, SnodasError> {
    let mut bytes = Vec::new();
    reader
        .take((maximum as u64).saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|_| SnodasError::CorruptArchive)?;
    if bytes.len() > maximum {
        return Err(error);
    }
    Ok(bytes)
}
