//! Sidecar: given the end of a text fragment and candidate fragments, score which one continues it.
//! One JSON request per stdin line: {"query": "...", "candidates": ["...", ...]}
//! One JSON reply per stdout line:  {"lm": [...], "nsp": [...]}  (or {"error": "..."})
//! Tiers: default loads both models; `--lm-only` loads only the language model and omits "nsp".
//! (The rules-only tier does not start this process at all.)
//! Threads: `RAYON_NUM_THREADS`, or up to six.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

mod lm;
mod weights;

use anyhow::{anyhow, Context, Result};
use candle_core::{Device, Module, Tensor};
use candle_nn::Linear;
use candle_transformers::models::bert;
use lm::Lm;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use tokenizers::{Tokenizer, TruncationParams};

#[derive(Deserialize)]
struct Request {
    query: String,
    candidates: Vec<String>,
}

#[derive(Serialize)]
struct Reply {
    /// Mean log-probability of each candidate's opening tokens, read as a continuation of the query.
    lm: Vec<f32>,
    /// BERT next-sentence log-probability that each candidate follows the query.
    #[serde(skip_serializing_if = "Option::is_none")]
    nsp: Option<Vec<f32>>,
}

fn last_chars(s: &str, n: usize) -> &str {
    let count = s.chars().count();
    match s.char_indices().nth(count.saturating_sub(n)) {
        Some((i, _)) => &s[i..],
        None => s,
    }
}

fn first_chars(s: &str, n: usize) -> &str {
    s.char_indices().nth(n).map_or(s, |(i, _)| &s[..i])
}

fn config<T: serde::de::DeserializeOwned>(dir: &Path) -> Result<T> {
    let text = std::fs::read_to_string(dir.join("config.json"))
        .with_context(|| dir.display().to_string())?;
    Ok(serde_json::from_str(&text)?)
}

fn tokenizer(dir: &Path) -> Result<Tokenizer> {
    Tokenizer::from_file(dir.join("tokenizer.json")).map_err(|e| anyhow!(e))
}

struct Nsp {
    model: bert::BertModel,
    pooler: Linear,
    head: Linear,
    tokenizer: Tokenizer,
}

impl Nsp {
    fn load(dir: &Path) -> Result<Self> {
        let config: bert::Config = config(dir)?;
        // this checkpoint uses the original TensorFlow names for layer-norm weights
        let vb = weights::load(dir)?.rename_f(|name| {
            name.replace("LayerNorm.weight", "LayerNorm.gamma")
                .replace("LayerNorm.bias", "LayerNorm.beta")
        });
        let model = bert::BertModel::load(vb.pp("bert"), &config)?;
        let pooler = candle_nn::linear(
            config.hidden_size,
            config.hidden_size,
            vb.pp("bert.pooler.dense"),
        )?;
        let head = candle_nn::linear(config.hidden_size, 2, vb.pp("cls.seq_relationship"))?;
        let mut tokenizer = tokenizer(dir)?;
        tokenizer
            .with_truncation(Some(TruncationParams {
                max_length: 256,
                ..Default::default()
            }))
            .map_err(|e| anyhow!(e))?;
        tokenizer.with_padding(None);
        Ok(Self {
            model,
            pooler,
            head,
            tokenizer,
        })
    }

    fn score(&self, query: &str, candidates: &[String]) -> Result<Vec<f32>> {
        let head = last_chars(query, 300);
        let one = |c: &String| -> Result<f32> {
            let enc = self
                .tokenizer
                .encode((head, first_chars(c, 160)), true)
                .map_err(|e| anyhow!(e))?;
            let ids = Tensor::new(enc.get_ids(), &Device::Cpu)?.unsqueeze(0)?;
            let types = Tensor::new(enc.get_type_ids(), &Device::Cpu)?.unsqueeze(0)?;
            let hidden = self.model.forward(&ids, &types, None)?;
            let cls = hidden.narrow(1, 0, 1)?.squeeze(1)?;
            let logits = self
                .head
                .forward(&self.pooler.forward(&cls)?.tanh()?)?
                .squeeze(0)?;
            Ok(candle_nn::ops::log_softmax(&logits, 0)?.to_vec1::<f32>()?[0])
        };
        candidates.par_iter().map(one).collect()
    }
}

/// More threads than this did not answer faster on a 20-thread laptop, only used more CPU and memory.
const THREADS: usize = 6;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = PathBuf::from(
        args.first()
            .context("usage: news-scorer <models-dir> [--lm-only]")?,
    );
    let lm_only = args.iter().any(|a| a == "--lm-only");
    // read by both the candidate thread pool and the matrix multiplication inside candle
    if std::env::var_os("RAYON_NUM_THREADS").is_none() {
        let cores = std::thread::available_parallelism().map_or(1, usize::from);
        std::env::set_var("RAYON_NUM_THREADS", cores.min(THREADS).to_string());
    }
    let lm = Lm::load(&dir.join("lm"))?;
    let nsp = (!lm_only)
        .then(|| Nsp::load(&dir.join("nsp")))
        .transpose()?;
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines() {
        let reply = serde_json::from_str::<Request>(&line?)
            .map_err(anyhow::Error::from)
            .and_then(|r| {
                Ok(Reply {
                    lm: lm.score(&r.query, &r.candidates)?,
                    nsp: nsp
                        .as_ref()
                        .map(|m| m.score(&r.query, &r.candidates))
                        .transpose()?,
                })
            });
        match reply {
            Ok(r) => serde_json::to_writer(&mut out, &r)?,
            Err(e) => {
                serde_json::to_writer(&mut out, &serde_json::json!({ "error": format!("{e:#}") }))?
            }
        }
        out.write_all(b"\n")?;
        out.flush()?;
    }
    Ok(())
}
