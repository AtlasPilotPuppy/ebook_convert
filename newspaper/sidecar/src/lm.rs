//! SmolLM2 (a Llama model) scoring. It has its own forward pass because the one in candle-transformers
//! returns only the last position's logits, which forces one pass per token.

use std::path::Path;

use anyhow::{anyhow, Context, Result};
use candle_core::{DType, Device, Module, Tensor, D};
use candle_nn::{rms_norm, RmsNorm, VarBuilder};
use candle_transformers::models::llama;
use rayon::prelude::*;
use tokenizers::Tokenizer;

use crate::{config, first_chars, last_chars, tokenizer, weights};

/// Keys and values of every layer, each (batch, key heads, positions, head size).
type Kv = Vec<(Tensor, Tensor)>;

/// Weights of the linear layers are kept transposed, (inputs, outputs), ready for `matmul`.
struct Layer {
    norm1: RmsNorm,
    q: Tensor,
    k: Tensor,
    v: Tensor,
    o: Tensor,
    norm2: RmsNorm,
    gate: Tensor,
    up: Tensor,
    down: Tensor,
}

pub struct Lm {
    embed: Tensor,
    layers: Vec<Layer>,
    norm: RmsNorm,
    cos: Tensor,
    sin: Tensor,
    heads: usize,
    kv_heads: usize,
    head_dim: usize,
    tokenizer: Tokenizer,
}

fn linear(vb: VarBuilder, inputs: usize, outputs: usize) -> candle_core::Result<Tensor> {
    vb.get((outputs, inputs), "weight")?.t()
}

impl Lm {
    pub fn load(dir: &Path) -> Result<Self> {
        let c = config::<llama::LlamaConfig>(dir)?;
        let (hidden, inter) = (c.hidden_size, c.intermediate_size);
        let (heads, kv_heads) = (c.num_attention_heads, c.num_key_value_heads());
        let head_dim = hidden / heads;
        let vb = weights::load(dir)?;
        let layers = (0..c.num_hidden_layers)
            .map(|i| {
                let vb = vb.pp(format!("model.layers.{i}"));
                let (attn, mlp) = (vb.pp("self_attn"), vb.pp("mlp"));
                Ok(Layer {
                    norm1: rms_norm(hidden, c.rms_norm_eps, vb.pp("input_layernorm"))?,
                    q: linear(attn.pp("q_proj"), hidden, heads * head_dim)?,
                    k: linear(attn.pp("k_proj"), hidden, kv_heads * head_dim)?,
                    v: linear(attn.pp("v_proj"), hidden, kv_heads * head_dim)?,
                    o: linear(attn.pp("o_proj"), heads * head_dim, hidden)?,
                    norm2: rms_norm(hidden, c.rms_norm_eps, vb.pp("post_attention_layernorm"))?,
                    gate: linear(mlp.pp("gate_proj"), hidden, inter)?,
                    up: linear(mlp.pp("up_proj"), hidden, inter)?,
                    down: linear(mlp.pp("down_proj"), inter, hidden)?,
                })
            })
            .collect::<candle_core::Result<Vec<_>>>()?;
        // rotary position tables
        let theta: Vec<f32> = (0..head_dim)
            .step_by(2)
            .map(|i| 1.0 / c.rope_theta.powf(i as f32 / head_dim as f32))
            .collect();
        let n = theta.len();
        let positions = c.max_position_embeddings;
        let angles = Tensor::arange(0, positions as u32, &Device::Cpu)?
            .to_dtype(DType::F32)?
            .reshape((positions, 1))?
            .matmul(&Tensor::from_vec(theta, (1, n), &Device::Cpu)?)?;
        Ok(Self {
            // the output layer is tied to the embedding
            embed: vb.get((c.vocab_size, hidden), "model.embed_tokens.weight")?,
            layers,
            norm: rms_norm(hidden, c.rms_norm_eps, vb.pp("model.norm"))?,
            cos: angles.cos()?,
            sin: angles.sin()?,
            heads,
            kv_heads,
            head_dim,
            tokenizer: tokenizer(dir)?,
        })
    }

    /// Run tokens that follow those of `past`. Returns their states before the final norm, (tokens, hidden),
    /// and the keys and values including `past`.
    fn forward(&self, ids: &[u32], past: Option<&Kv>) -> candle_core::Result<(Tensor, Kv)> {
        let (h, kvh, hd) = (self.heads, self.kv_heads, self.head_dim);
        let repeat = h / kvh;
        let len = ids.len();
        let start = match past {
            Some(p) => p[0].0.dim(2)?,
            None => 0,
        };
        let total = start + len;
        let cos = self.cos.narrow(0, start, len)?;
        let sin = self.sin.narrow(0, start, len)?;
        // a position sees the past, itself and the positions before it
        let mask: Vec<f32> = (0..repeat * len)
            .flat_map(|r| {
                (0..total).map(move |j| {
                    if j > start + r % len {
                        f32::NEG_INFINITY
                    } else {
                        0.0
                    }
                })
            })
            .collect();
        let mask = Tensor::from_vec(mask, (repeat * len, total), &Device::Cpu)?;
        let scale = 1.0 / (hd as f64).sqrt();

        let mut x = self
            .embed
            .index_select(&Tensor::new(ids, &Device::Cpu)?, 0)?;
        let mut kvs = Vec::with_capacity(self.layers.len());
        for (i, layer) in self.layers.iter().enumerate() {
            let split = |w: &Tensor, x: &Tensor, n: usize| -> candle_core::Result<Tensor> {
                x.matmul(w)?
                    .reshape((1, len, n, hd))?
                    .transpose(1, 2)?
                    .contiguous()
            };
            let y = layer.norm1.forward(&x)?;
            let q = candle_nn::rotary_emb::rope(&split(&layer.q, &y, h)?, &cos, &sin)?;
            let mut k = candle_nn::rotary_emb::rope(&split(&layer.k, &y, kvh)?, &cos, &sin)?;
            let mut v = split(&layer.v, &y, kvh)?;
            if let Some(p) = past {
                k = Tensor::cat(&[&p[i].0, &k], 2)?.contiguous()?;
                v = Tensor::cat(&[&p[i].1, &v], 2)?.contiguous()?;
            }
            // heads that share a key head sit next to each other: treat them as one longer query
            let q = q.reshape((1, kvh, repeat * len, hd))?;
            let att = (q.matmul(&k.transpose(2, 3)?)? * scale)?;
            let att = candle_nn::ops::softmax_last_dim(&att.broadcast_add(&mask)?)?;
            let y = att
                .matmul(&v)?
                .reshape((1, h, len, hd))?
                .transpose(1, 2)?
                .contiguous()?;
            x = (x + y.reshape((len, h * hd))?.matmul(&layer.o)?)?;
            let y = layer.norm2.forward(&x)?;
            let y = (candle_nn::ops::silu(&y.matmul(&layer.gate)?)? * y.matmul(&layer.up)?)?;
            x = (x + y.matmul(&layer.down)?)?;
            kvs.push((k, v));
        }
        Ok((x, kvs))
    }

    /// Log-probability of `targets[n]` as the token after row `rows[n]` of the states `x`.
    fn log_probs(
        &self,
        x: &Tensor,
        rows: &[u32],
        targets: &[u32],
    ) -> candle_core::Result<Vec<f32>> {
        if rows.is_empty() {
            return Ok(Vec::new());
        }
        let x = x.index_select(&Tensor::new(rows, &Device::Cpu)?, 0)?;
        let logits = self.norm.forward(&x)?.matmul(&self.embed.t()?)?;
        let targets = Tensor::from_slice(targets, (targets.len(), 1), &Device::Cpu)?;
        candle_nn::ops::log_softmax(&logits, D::Minus1)?
            .contiguous()?
            .gather(&targets, 1)?
            .flatten_all()?
            .to_vec1()
    }

    /// Mean log-probability of each candidate's opening tokens, read as a continuation of the query.
    pub fn score(&self, query: &str, candidates: &[String]) -> Result<Vec<f32>> {
        let head = last_chars(query, 300);
        let mut jobs = Vec::new();
        for c in candidates {
            let text = first_chars(c, 80);
            // a word split across columns is rejoined before scoring
            let (full, cut) = match head.strip_suffix('-') {
                Some(stem) => (format!("{stem}{text}"), stem.chars().count()),
                None => (format!("{head} {text}"), head.chars().count()),
            };
            let enc = self
                .tokenizer
                .encode_char_offsets(full, true)
                .map_err(|e| anyhow!(e))?;
            let split = enc
                .get_offsets()
                .iter()
                .position(|&(_, end)| end > cut)
                .unwrap_or(enc.len())
                .max(1);
            jobs.push((enc.get_ids().to_vec(), split));
        }
        // every candidate starts with the same opening tokens: run them once and reuse the keys and values
        let Some(shared) = jobs.iter().map(|(_, split)| *split).min() else {
            return Ok(Vec::new());
        };
        let opening = jobs[0]
            .0
            .get(..shared)
            .context("nothing to score: the text has no tokens")?;
        let past = match &opening[..shared - 1] {
            [] => None,
            ids => Some(self.forward(ids, None)?.1),
        };
        // each candidate's own input starts at the last shared token and stops before its last token
        let inputs: Vec<Vec<u32>> = jobs
            .iter()
            .map(|(ids, _)| {
                let rest = ids.get(shared..ids.len().saturating_sub(1)).unwrap_or(&[]);
                opening[shared - 1..].iter().chain(rest).copied().collect()
            })
            .collect();
        // position in its input and token id, for every token of a candidate that is scored
        let wanted: Vec<Vec<(u32, u32)>> = jobs
            .iter()
            .map(|(ids, split)| {
                (*split..ids.len())
                    .map(|i| ((i - shared) as u32, ids[i]))
                    .collect()
            })
            .collect();
        // one pass per candidate, candidates side by side
        let found = inputs
            .par_iter()
            .zip(&wanted)
            .map(|(input, wanted)| {
                let x = self.forward(input, past.as_ref())?.0;
                let (rows, targets): (Vec<u32>, Vec<u32>) = wanted.iter().copied().unzip();
                self.log_probs(&x, &rows, &targets)
            })
            .collect::<candle_core::Result<Vec<_>>>()?;
        Ok(found
            .iter()
            .map(|p| p.iter().fold(0.0f32, |a, b| a + b) / p.len().max(1) as f32)
            .collect())
    }
}
