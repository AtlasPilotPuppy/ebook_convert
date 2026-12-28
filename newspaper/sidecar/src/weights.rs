//! Reads a safetensors file one tensor at a time, so loading needs no second copy of the weights in memory.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Mutex;

use anyhow::{Context, Result};
use candle_core::{DType, Device, Shape, Tensor};
use candle_nn::var_builder::SimpleBackend;
use candle_nn::VarBuilder;
use serde::Deserialize;

#[derive(Deserialize)]
struct Entry {
    dtype: String,
    shape: Vec<usize>,
    data_offsets: [u64; 2],
}

struct Weights {
    file: Mutex<File>,
    /// Where tensor data starts: after the 8-byte header length and the header.
    base: u64,
    tensors: HashMap<String, Entry>,
}

impl Weights {
    fn read(&self, name: &str, dtype: DType, dev: &Device) -> candle_core::Result<Tensor> {
        let e = self
            .tensors
            .get(name)
            .ok_or_else(|| candle_core::Error::Msg(format!("no tensor {name}")))?;
        let stored = match e.dtype.as_str() {
            "F32" => DType::F32,
            "F16" => DType::F16,
            "BF16" => DType::BF16,
            other => candle_core::bail!("tensor {name} has unsupported type {other}"),
        };
        let [start, end] = e.data_offsets;
        let mut bytes = vec![0u8; end.saturating_sub(start) as usize];
        {
            let mut file = self
                .file
                .lock()
                .map_err(|_| candle_core::Error::Msg("weight file lock".into()))?;
            file.seek(SeekFrom::Start(self.base + start))?;
            file.read_exact(&mut bytes)?;
        }
        Tensor::from_raw_buffer(&bytes, stored, &e.shape, dev)?.to_dtype(dtype)
    }
}

impl SimpleBackend for Weights {
    fn get(
        &self,
        s: Shape,
        name: &str,
        _: candle_nn::Init,
        dtype: DType,
        dev: &Device,
    ) -> candle_core::Result<Tensor> {
        let t = self.read(name, dtype, dev)?;
        if t.shape() != &s {
            candle_core::bail!("tensor {name} has shape {:?}, expected {s:?}", t.shape());
        }
        Ok(t)
    }

    fn get_unchecked(&self, name: &str, dtype: DType, dev: &Device) -> candle_core::Result<Tensor> {
        self.read(name, dtype, dev)
    }

    fn contains_tensor(&self, name: &str) -> bool {
        self.tensors.contains_key(name)
    }
}

/// F32 weights of the model in `dir`.
pub fn load(dir: &Path) -> Result<VarBuilder<'static>> {
    let path = dir.join("model.safetensors");
    let mut file = File::open(&path).with_context(|| path.display().to_string())?;
    let mut len = [0u8; 8];
    file.read_exact(&mut len)?;
    let len = u64::from_le_bytes(len);
    let mut header = Vec::new();
    (&file).take(len).read_to_end(&mut header)?;
    let mut json: HashMap<String, serde_json::Value> = serde_json::from_slice(&header)?;
    json.remove("__metadata__");
    let tensors = json
        .into_iter()
        .map(|(name, v)| Ok((name, serde_json::from_value(v)?)))
        .collect::<Result<_>>()?;
    let weights = Weights {
        file: Mutex::new(file),
        base: 8 + len,
        tensors,
    };
    Ok(VarBuilder::from_backend(
        Box::new(weights),
        DType::F32,
        Device::Cpu,
    ))
}
