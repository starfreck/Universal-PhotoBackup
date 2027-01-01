//! MobileCLIP2-S0 local ONNX vision + text embedding engine.

use std::path::Path;
use std::sync::{Mutex, OnceLock};

use image::imageops::FilterType;
use image::DynamicImage;
use ort::session::Session;
use ort::value::Tensor;
use tokenizers::{EncodeOptions, Tokenizer};

use crate::BackupError;
use crate::ai::db::l2_normalize;
use crate::ai::models::{
    ModelPack, ort_library_path, text_model_path_for, tokenizer_path_for, vision_model_path_for,
};

pub const CLIP_IMAGE_SIZE: u32 = 256;
pub const CLIP_CONTEXT_LEN: usize = 77;

static ORT_ENV: OnceLock<ort::environment::Environment> = OnceLock::new();

fn ensure_ort_env(ai_dir: &Path) -> Result<&'static ort::environment::Environment, BackupError> {
    if let Some(env) = ORT_ENV.get() {
        return Ok(env);
    }
    let ort_lib = ort_library_path(ai_dir).ok_or_else(|| {
        BackupError::Device("ONNX Runtime is not available for this OS/architecture".into())
    })?;
    if !ort_lib.exists() {
        return Err(BackupError::Device(
            "ONNX Runtime is not downloaded yet; enable On-Device AI in Settings".into(),
        ));
    }

    let env = ort::init_from(&ort_lib)
        .map_err(|e| BackupError::Device(format!("Failed loading ONNX Runtime ({}): {e}", ort_lib.display())))?
        .with_name("uphotobackup")
        .build()
        .map_err(|e| BackupError::Device(format!("Failed building ONNX Runtime env: {e}")))?;
    let _ = ORT_ENV.set(env);
    ORT_ENV
        .get()
        .ok_or_else(|| BackupError::Device("Failed storing ONNX Runtime env".into()))
}

pub(crate) fn build_cpu_session(ai_dir: &Path, model_file: &Path) -> Result<Session, BackupError> {
    build_accelerated_session(ai_dir, model_file, false)
}

/// Builds an ONNX Runtime session using CoreML (macOS) or DirectML (Windows) for fixed-shape
/// vision/face models when `prefer_gpu` is true, falling back cleanly to CPU EP on error.
pub(crate) fn build_accelerated_session(
    ai_dir: &Path,
    model_file: &Path,
    prefer_gpu: bool,
) -> Result<Session, BackupError> {
    let env = ensure_ort_env(ai_dir)?;

    if prefer_gpu {
        #[cfg(target_os = "macos")]
        {
            if let Ok(builder) = Session::builder(env)
                && let Ok(mut builder) = builder.with_execution_providers([
                    ort::ep::CoreML::default()
                        .with_static_input_shapes(true)
                        .build(),
                    ort::ep::CPU::default().build(),
                ])
                && let Ok(sess) = builder.commit_from_file(model_file)
            {
                return Ok(sess);
            }
        }
        #[cfg(target_os = "windows")]
        {
            if let Ok(builder) = Session::builder(env)
                && let Ok(mut builder) = builder.with_execution_providers([
                    ort::ep::DirectML::default().build(),
                    ort::ep::CPU::default().build(),
                ])
                && let Ok(sess) = builder.commit_from_file(model_file)
            {
                return Ok(sess);
            }
        }
    }

    let builder = Session::builder(env)
        .map_err(|e| BackupError::Device(format!("ORT SessionBuilder failed: {e}")))?;
    let builder = builder
        .with_execution_providers([ort::ep::CPU::default().build()])
        .map_err(|e| BackupError::Device(format!("CPU EP config failed: {e}")))?;

    builder
        .with_intra_threads(2)
        .map_err(|e| BackupError::Device(format!("ORT threads config failed: {e}")))?
        .commit_from_file(model_file)
        .map_err(|e| BackupError::Device(format!("Failed loading ONNX model {}: {e}", model_file.display())))
}

/// Thread-safe loaded MobileCLIP2 vision + text ONNX engine (`light` S0 or `accurate` S2).
///
/// Dropped immediately on AI Opt-Out so model RAM is freed while keeping any idle cost zero.
pub struct MobileClipEngine {
    pack: ModelPack,
    vision: Mutex<Session>,
    text: Mutex<Session>,
    tokenizer: Tokenizer,
}

impl MobileClipEngine {
    pub fn load(ai_root: &Path) -> Result<Self, BackupError> {
        Self::load_pack(ai_root, ModelPack::Light)
    }

    pub fn load_pack(ai_root: &Path, pack: ModelPack) -> Result<Self, BackupError> {
        // Vision model has fixed [1,3,256,256] shape -> safe for CoreML/DirectML GPU EP.
        let vision = build_accelerated_session(ai_root, &vision_model_path_for(ai_root, pack), true)?;
        // Text encoder stays on CPU EP for quantized INT8 numerical stability.
        let text = build_cpu_session(ai_root, &text_model_path_for(ai_root, pack))?;
        let tokenizer = tokenizers::from_file(tokenizer_path_for(ai_root, pack))
            .map_err(|e| BackupError::Device(format!("Failed loading CLIP tokenizer: {e}")))?;

        Ok(Self {
            pack,
            vision: Mutex::new(vision),
            text: Mutex::new(text),
            tokenizer,
        })
    }

    pub fn pack(&self) -> ModelPack {
        self.pack
    }

    pub fn embed_image(&self, img: &DynamicImage) -> Result<Vec<f32>, BackupError> {
        let sz = self.pack.image_size();
        let (mean, std) = self.pack.image_norm();
        let data = preprocess_clip_image_for(img, sz, mean, std);
        let tensor = Tensor::from_array((vec![1usize, 3, sz as usize, sz as usize], data))
            .map_err(|e| BackupError::Device(format!("Vision tensor failed: {e}")))?;
        let mut session = self
            .vision
            .lock()
            .map_err(|_| BackupError::Device("Vision session mutex poisoned".into()))?;
        let outputs = session
            .run(ort::inputs![tensor])
            .map_err(|e| BackupError::Device(format!("Vision inference failed: {e}")))?;
        let (_, slice) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| BackupError::Device(format!("Vision output extract failed: {e}")))?;
        let mut vec = slice.to_vec();
        if vec.is_empty() || !vec.iter().all(|v| v.is_finite()) {
            return Err(BackupError::Device("Vision model produced non-finite embedding".into()));
        }
        l2_normalize(&mut vec);
        Ok(vec)
    }

    pub fn embed_text(&self, query: &str) -> Result<Vec<f32>, BackupError> {
        let encodings = self
            .tokenizer
            .encode(query, &EncodeOptions::default())
            .wait()
            .map_err(|e| BackupError::Device(format!("Tokenization failed: {e}")))?;
        let ids_raw = encodings
            .first()
            .map(|e| e.ids())
            .unwrap_or(&[]);
        let padded = pad_or_truncate_token_ids(ids_raw, CLIP_CONTEXT_LEN);

        let tensor = Tensor::from_array((vec![1usize, CLIP_CONTEXT_LEN], padded))
            .map_err(|e| BackupError::Device(format!("Text tensor failed: {e}")))?;
        let mut session = self
            .text
            .lock()
            .map_err(|_| BackupError::Device("Text session mutex poisoned".into()))?;
        let outputs = session
            .run(ort::inputs![tensor])
            .map_err(|e| BackupError::Device(format!("Text inference failed: {e}")))?;
        let (_, slice) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| BackupError::Device(format!("Text output extract failed: {e}")))?;
        let mut vec = slice.to_vec();
        if vec.is_empty() || !vec.iter().all(|v| v.is_finite()) {
            return Err(BackupError::Device("Text model produced non-finite embedding".into()));
        }
        l2_normalize(&mut vec);
        Ok(vec)
    }
}

/// Shortest-edge bilinear resize to 256, center-crop 256x256, and CLIP-normalized NCHW `[1,3,256,256]`.
pub fn preprocess_clip_image(img: &DynamicImage) -> Vec<f32> {
    preprocess_clip_image_for(img, CLIP_IMAGE_SIZE, [0.0, 0.0, 0.0], [1.0, 1.0, 1.0])
}

pub fn preprocess_clip_image_for(
    img: &DynamicImage,
    target: u32,
    mean: [f32; 3],
    std: [f32; 3],
) -> Vec<f32> {
    let w = img.width().max(1);
    let h = img.height().max(1);

    let (new_w, new_h) = if w < h {
        let scaled_h = ((h as f64) * (target as f64) / (w as f64)).round().max(target as f64) as u32;
        (target, scaled_h)
    } else {
        let scaled_w = ((w as f64) * (target as f64) / (h as f64)).round().max(target as f64) as u32;
        (scaled_w, target)
    };

    let resized = img.resize_exact(new_w, new_h, FilterType::Triangle);
    let crop_x = (new_w.saturating_sub(target)) / 2;
    let crop_y = (new_h.saturating_sub(target)) / 2;
    let cropped = resized.crop_imm(crop_x, crop_y, target, target).to_rgb8();

    let plane = (target * target) as usize;
    let mut nchw = vec![0.0f32; 3 * plane];
    let (r_plane, rest) = nchw.split_at_mut(plane);
    let (g_plane, b_plane) = rest.split_at_mut(plane);

    for (i, px) in cropped.pixels().enumerate() {
        r_plane[i] = (px[0] as f32 / 255.0 - mean[0]) / std[0];
        g_plane[i] = (px[1] as f32 / 255.0 - mean[1]) / std[1];
        b_plane[i] = (px[2] as f32 / 255.0 - mean[2]) / std[2];
    }
    nchw
}

pub fn pad_or_truncate_token_ids(ids: &[u32], context_len: usize) -> Vec<i64> {
    let mut out = vec![0i64; context_len];
    for (dst, &src) in out.iter_mut().zip(ids.iter()) {
        *dst = src as i64;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage};

    #[test]
    fn clip_image_preprocess_shape_and_range() {
        let img = DynamicImage::ImageRgb8(RgbImage::from_pixel(400, 200, Rgb([255, 128, 0])));
        let out = preprocess_clip_image(&img);
        assert_eq!(out.len(), 3 * 256 * 256);
        assert!(out.iter().all(|v| v.is_finite() && *v >= 0.0 && *v <= 1.0));
    }

    #[test]
    fn clip_token_padding_truncates_and_pads() {
        assert_eq!(pad_or_truncate_token_ids(&[49406, 12, 49407], 5), vec![49406, 12, 49407, 0, 0]);
        assert_eq!(pad_or_truncate_token_ids(&[1, 2, 3, 4], 2), vec![1, 2]);
    }

    #[test]
    #[ignore]
    fn live_mobileclip_diagnostic() {
        use crate::ai::db::dot_product;
        use crate::ai::models::ai_cache_dir;

        let dir = ai_cache_dir();
        if !crate::ai::models::is_pack_ready_in(&dir, ModelPack::Light) {
            return;
        }
        let engine = MobileClipEngine::load_pack(&dir, ModelPack::Light).unwrap();
        {
            let v = engine.vision.lock().unwrap();
            eprintln!("VISION in={:?} out={:?}", v.inputs(), v.outputs());
            let t = engine.text.lock().unwrap();
            eprintln!("TEXT in={:?} out={:?}", t.inputs(), t.outputs());
        }
        let enc = engine
            .tokenizer
            .encode("a photo of a red square", &EncodeOptions::default())
            .wait()
            .unwrap();
        eprintln!("tokens: {:?}", enc.first().map(|e| e.ids()));

        let red = DynamicImage::ImageRgb8(RgbImage::from_pixel(256, 256, Rgb([230, 20, 20])));
        let blue = DynamicImage::ImageRgb8(RgbImage::from_pixel(256, 256, Rgb([20, 20, 230])));
        let v_red_img = engine.embed_image(&red).unwrap();
        let v_blue_img = engine.embed_image(&blue).unwrap();
        let v_red_txt = engine.embed_text("a photo of a red square").unwrap();
        let v_blue_txt = engine.embed_text("a photo of a blue square").unwrap();

        let rr = dot_product(&v_red_img, &v_red_txt);
        let rb = dot_product(&v_red_img, &v_blue_txt);
        let bb = dot_product(&v_blue_img, &v_blue_txt);
        let br = dot_product(&v_blue_img, &v_red_txt);
        eprintln!("rr={rr:.4} rb={rb:.4} bb={bb:.4} br={br:.4}");
        let real_path = Path::new("/Users/vasu/Documents/Nidhi's iPhone Backup/IMG_0001.JPG");
        if real_path.exists() {
            if let Some(real_img) = crate::thumbnails::decode_local_image_for_ai(real_path, &dir) {
                let rv = engine.embed_image(&real_img).unwrap();
                for q in ["person smiling portrait", "man wearing glasses", "woman indoor portrait", "car street outdoors", "food plate", "receipt document text"] {
                    let qv = engine.embed_text(q).unwrap();
                    eprintln!("REAL IMG_0001 vs {q:?}: {:.4}", dot_product(&rv, &qv));
                }
            }
        }
        assert!(rr > rb && bb > br);
    }
}
