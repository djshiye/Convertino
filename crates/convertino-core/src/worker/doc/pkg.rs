//! Writing small ZIP packages (DOCX, ODT, ODS).

use std::io::{Cursor, Write};

use zip::CompressionMethod;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use crate::protocol::WorkerError;

/// A ZIP archive being built in memory.
pub struct Pkg {
    zip: ZipWriter<Cursor<Vec<u8>>>,
}

impl Pkg {
    /// An empty archive.
    pub fn new() -> Self {
        Pkg {
            zip: ZipWriter::new(Cursor::new(Vec::new())),
        }
    }

    /// Adds a compressed entry.
    pub fn add(&mut self, name: &str, data: &str) -> Result<(), WorkerError> {
        let o = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        self.put(name, data, o)
    }

    /// Adds a binary entry, stored as is (pictures are compressed already).
    pub fn add_bytes(&mut self, name: &str, data: &[u8]) -> Result<(), WorkerError> {
        let o = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Stored)
            .large_file(data.len() >= (u32::MAX as usize));
        self.put_bytes(name, data, o)
    }

    /// Adds an entry stored without compression (ODF's `mimetype`).
    pub fn add_stored(&mut self, name: &str, data: &str) -> Result<(), WorkerError> {
        let o = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        self.put(name, data, o)
    }

    fn put(&mut self, name: &str, data: &str, o: SimpleFileOptions) -> Result<(), WorkerError> {
        self.put_bytes(name, data.as_bytes(), o)
    }

    fn put_bytes(
        &mut self,
        name: &str,
        data: &[u8],
        o: SimpleFileOptions,
    ) -> Result<(), WorkerError> {
        self.zip
            .start_file(name, o)
            .map_err(|_| WorkerError::Failed)?;
        self.zip.write_all(data).map_err(|_| WorkerError::Failed)
    }

    /// Finishes the archive and returns its bytes.
    pub fn finish(self) -> Result<Vec<u8>, WorkerError> {
        let cur = self.zip.finish().map_err(|_| WorkerError::Failed)?;
        Ok(cur.into_inner())
    }
}
