//! Specialized PP-OCRv6 small CPU path. The NCHWc graphs below use eight
//! lanes per channel block. Never pass them to a runtime using another layout.
mod entrance;
mod pointwise;
mod tail;

use super::{CPU, Environment, GraphOptimizationLevel, Session, TensorRef, cpu_options};
use ort::{
    memory::Allocator,
    session::{OutputSelector, SessionOutputs},
    value::Tensor,
};

use sha2::{Digest, Sha256};
use std::{
    path::Path,
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

static MATCH: OnceLock<bool> = OnceLock::new();
const MODEL: &str = "090f04abcd9d9a7498bc4ebf677e4cb9bdce1fe4197ddb7e529f1ef44e1ff94f";
const RUNTIME: &str = "69d8e6d3879a3b4001cdc74c8ed9ccc7e7f799a5b847059738323404519ec471";

fn hex(hash: &[u8]) -> String {
    hash.iter().map(|v| format!("{v:02x}")).collect()
}

pub(super) fn record_runtime(path: Option<&Path>) {
    MATCH.get_or_init(|| {
        let Some(mut f) = path.and_then(|p| std::fs::File::open(p).ok()) else {
            return false;
        };
        let mut hash = Sha256::new();
        use std::io::Read;
        let mut buf = [0u8; 32768];
        loop {
            match f.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => hash.update(&buf[..n]),
                Err(_) => return false,
            }
        }
        hex(&hash.finalize()) == RUNTIME
    });
}

pub(super) struct Pipeline {
    early: Session,
    workers: Vec<(Session, Session)>,
    late: Session,
    sigmoid: Session,
}

fn session(
    env: &Environment,
    model: &[u8],
    threads: usize,
    arena: bool,
) -> Result<Session, String> {
    let create = || -> ort::Result<Session> {
        let mut b = Session::builder(env)?
            .with_intra_threads(threads)?
            .with_inter_threads(1)?
            .with_execution_providers([CPU::default().with_arena_allocator(arena).build()])?
            .with_optimization_level(GraphOptimizationLevel::Level3)?
            .with_memory_pattern(false)?
            .with_config_entry("session.intra_op.allow_spinning", "0")?
            .with_config_entry("session.inter_op.allow_spinning", "0")?;
        b.commit_from_memory(model)
    };
    create().map_err(|e| e.to_string())
}

impl Pipeline {
    pub(super) fn try_new(env: &Environment, model: &[u8], cores: usize) -> Option<Box<Self>> {
        if std::env::var_os("SCREEN_TO_SEARCH_STOCK_OCR").is_some()
            || !is_x86_feature_detected!("avx2")
            || !is_x86_feature_detected!("fma")
            || is_x86_feature_detected!("avx512f")
            || MATCH.get() != Some(&true)
            || hex(&Sha256::digest(model)) != MODEL
        {
            return None;
        }
        let n = cores.min(6);
        let workers = (0..n)
            .map(|_| {
                Some((
                    session(env, include_bytes!("data/up.onnx"), 1, true).ok()?,
                    session(env, include_bytes!("data/down.onnx"), 1, true).ok()?,
                ))
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Box::new(Self {
            workers,
            early: session(env, include_bytes!("data/early.onnx"), n, true).ok()?,
            late: session(env, include_bytes!("data/late.onnx"), cores, true).ok()?,
            sigmoid: session(env, include_bytes!("data/sig.onnx"), n.min(3), false).ok()?,
        }))
    }

    pub(super) fn run<'a>(
        &'a mut self,
        input: &mut [f32],
        height: usize,
        width: usize,
        cancel: &AtomicBool,
    ) -> Result<SessionOutputs<'a>, String> {
        if height == 0
            || width == 0
            || height % 32 != 0
            || width % 32 != 0
            || height > 8192
            || width > 8192
            || input.len() != 3 * height * width
        {
            return Err("Invalid detector tensor dimensions".into());
        }
        let check = || {
            if cancel.load(Ordering::Relaxed) {
                Err("CANCELED".to_string())
            } else {
                Ok(())
            }
        };
        let (h, w) = (height / 4, width / 4);
        let mut features = vec![0.; 24 * h * w];
        entrance::stem::<true>(
            input,
            height,
            width,
            &mut features,
            h.div_ceil(12).clamp(2, 24),
        );
        check()?;
        let err = |e: ort::Error| e.to_string();
        {
            let initial =
                TensorRef::from_array_view(([1usize, 24, h, w], &features[..])).map_err(err)?;
            let dst = Tensor::<f32>::new(&Allocator::default(), [1usize, 48, h, w]).map_err(err)?;
            let cfg = cpu_options()?
                .with_outputs(OutputSelector::default().preallocate("reorder_token_33", dst));
            let out = self
                .early
                .run_with_options(ort::inputs![initial], &cfg)
                .map_err(err)?;
            let (_, a) = out[0].try_extract_tensor::<f32>().map_err(err)?;
            if a.len() != 48 * h * w {
                return Err("Unexpected detector features".into());
            }
            // The input tensor has exactly enough space for the second block.
            features.resize(48 * h * w, 0.);
            pointwise::run(&mut self.workers, a, &mut features, h, w, 0)?;
            check()?;
            pointwise::run(&mut self.workers, &features, input, h, w, 1)?;
        }
        drop(features);
        check()?;
        let x = TensorRef::from_array_view(([1usize, 48, h, w], &input[..])).map_err(err)?;
        let dst = Tensor::<f32>::new(&Allocator::default(), [1usize, 24, h, w]).map_err(err)?;
        let cfg = cpu_options()?
            .with_outputs(OutputSelector::default().preallocate("p2o.pd_op.relu.18.0", dst));
        let out = self
            .late
            .run_with_options(ort::inputs![x], &cfg)
            .map_err(err)?;
        let (_, low) = out[0].try_extract_tensor::<f32>().map_err(err)?;
        if low.len() != 24 * h * w {
            return Err("Unexpected detector upsampling shape".into());
        }
        let map = &mut input[..height * width];
        tail::run(low, map, w);
        let x = TensorRef::from_array_view(([1usize, 1, height, width], &map[..])).map_err(err)?;
        self.sigmoid.run(ort::inputs![x]).map_err(err)
    }
}
