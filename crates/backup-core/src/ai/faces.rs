//! Local face detection (SCRFD-500M) + 5-point similarity alignment + ArcFace MobileFaceNet (w600k_mbf).

use std::path::Path;
use std::sync::Mutex;

use image::{DynamicImage, Rgb, RgbImage};
use ort::session::Session;
use ort::value::Tensor;

use crate::BackupError;
use crate::ai::clip::build_accelerated_session;
use crate::ai::db::l2_normalize;
use crate::ai::models::{ModelPack, face_det_model_path_for, face_rec_model_path_for};

pub const DET_INPUT_SIZE: u32 = 640;
pub const REC_INPUT_SIZE: u32 = 112;
const DET_SCORE_THRESHOLD: f32 = 0.62;
const MIN_FACE_SIZE_NORM: f32 = 0.035;
const DET_NMS_IOU_THRESHOLD: f32 = 0.40;
const MAX_FACES_PER_IMAGE: usize = 20;

/// Canonical ArcFace 112x112 5-point template: left eye, right eye, nose tip, left mouth, right mouth.
const ARCFACE_DST_LANDMARKS: [(f32, f32); 5] = [
    (38.2946, 51.6963),
    (73.5318, 51.5014),
    (56.0252, 71.7366),
    (41.5493, 92.3655),
    (70.7299, 92.2041),
];

#[derive(Debug, Clone)]
pub struct DetectedFace {
    /// Normalized [0..1] bounding box `(x, y, w, h)` in original image coordinates.
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub confidence: f32,
    /// 512-dim L2-normalized ArcFace embedding.
    pub embedding: Vec<f32>,
}

#[derive(Debug, Clone)]
struct RawDetection {
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
    score: f32,
    landmarks: [(f32, f32); 5],
}

/// Thread-safe ONNX face detection + recognition engine.
pub struct FaceEngine {
    pack: ModelPack,
    detector: Mutex<Session>,
    recognizer: Mutex<Session>,
}

impl FaceEngine {
    pub fn load(ai_root: &Path) -> Result<Self, BackupError> {
        Self::load_pack(ai_root, ModelPack::Light)
    }

    pub fn load_pack(ai_root: &Path, pack: ModelPack) -> Result<Self, BackupError> {
        let det_path = face_det_model_path_for(ai_root, pack);
        let rec_path = face_rec_model_path_for(ai_root, pack);
        if !det_path.exists() || !rec_path.exists() {
            return Err(BackupError::Device(
                "Face AI models are not downloaded yet; enable On-Device AI in Settings".into(),
            ));
        }
        let detector = build_accelerated_session(ai_root, &det_path, true)?;
        let recognizer = build_accelerated_session(ai_root, &rec_path, true)?;
        Ok(Self {
            pack,
            detector: Mutex::new(detector),
            recognizer: Mutex::new(recognizer),
        })
    }

    pub fn pack(&self) -> ModelPack {
        self.pack
    }

    /// Detects faces in `img`, aligns each 112x112 crop via 5-point landmarks, and embeds via MobileFaceNet.
    pub fn detect_and_embed(&self, img: &DynamicImage) -> Result<Vec<DetectedFace>, BackupError> {
        let rgb = img.to_rgb8();
        let orig_w = rgb.width().max(1) as f32;
        let orig_h = rgb.height().max(1) as f32;

        let (det_input, scale) = preprocess_scrfd_letterbox(&rgb);
        let det_tensor = Tensor::from_array((
            vec![1usize, 3, DET_INPUT_SIZE as usize, DET_INPUT_SIZE as usize],
            det_input,
        ))
        .map_err(|e| BackupError::Device(format!("Face det tensor failed: {e}")))?;

        let raw_dets = {
            let mut sess = self
                .detector
                .lock()
                .map_err(|_| BackupError::Device("Face detector mutex poisoned".into()))?;
            let outputs = sess
                .run(ort::inputs![det_tensor])
                .map_err(|e| BackupError::Device(format!("Face detection failed: {e}")))?;
            if outputs.len() < 9 {
                return Err(BackupError::Device("Unexpected SCRFD output count".into()));
            }
            let mut scores_list = Vec::with_capacity(3);
            let mut boxes_list = Vec::with_capacity(3);
            let mut kps_list = Vec::with_capacity(3);
            for i in 0..3 {
                let (_, sc) = outputs[i]
                    .try_extract_tensor::<f32>()
                    .map_err(|e| BackupError::Device(format!("SCRFD score extract failed: {e}")))?;
                let (_, bx) = outputs[i + 3]
                    .try_extract_tensor::<f32>()
                    .map_err(|e| BackupError::Device(format!("SCRFD box extract failed: {e}")))?;
                let (_, kp) = outputs[i + 6]
                    .try_extract_tensor::<f32>()
                    .map_err(|e| BackupError::Device(format!("SCRFD kps extract failed: {e}")))?;
                scores_list.push(sc.to_vec());
                boxes_list.push(bx.to_vec());
                kps_list.push(kp.to_vec());
            }
            decode_scrfd_outputs(&scores_list, &boxes_list, &kps_list, DET_SCORE_THRESHOLD)
        };

        let kept = nms_detections(raw_dets, DET_NMS_IOU_THRESHOLD, MAX_FACES_PER_IMAGE);
        let mut results = Vec::with_capacity(kept.len());

        for det in kept {
            let mapped_lms: [(f32, f32); 5] = det.landmarks.map(|(lx, ly)| (lx / scale, ly / scale));
            let rec_input = align_and_normalize_face(&rgb, &mapped_lms);
            let rec_tensor = Tensor::from_array((
                vec![1usize, 3, REC_INPUT_SIZE as usize, REC_INPUT_SIZE as usize],
                rec_input,
            ))
            .map_err(|e| BackupError::Device(format!("Face rec tensor failed: {e}")))?;

            let emb = {
                let mut sess = self
                    .recognizer
                    .lock()
                    .map_err(|_| BackupError::Device("Face recognizer mutex poisoned".into()))?;
                let outputs = sess
                    .run(ort::inputs![rec_tensor])
                    .map_err(|e| BackupError::Device(format!("Face recognition failed: {e}")))?;
                let (_, slice) = outputs[0]
                    .try_extract_tensor::<f32>()
                    .map_err(|e| BackupError::Device(format!("Face embedding extract failed: {e}")))?;
                let mut vec = slice.to_vec();
                if vec.is_empty() || !vec.iter().all(|v| v.is_finite()) {
                    continue;
                }
                l2_normalize(&mut vec);
                vec
            };

            let x1 = (det.x1 / scale / orig_w).clamp(0.0, 1.0);
            let y1 = (det.y1 / scale / orig_h).clamp(0.0, 1.0);
            let x2 = (det.x2 / scale / orig_w).clamp(0.0, 1.0);
            let y2 = (det.y2 / scale / orig_h).clamp(0.0, 1.0);
            let w = x2 - x1;
            let h = y2 - y1;
            // Skip tiny blurry crowd/background faces to keep People clusters clean.
            if w < MIN_FACE_SIZE_NORM || h < MIN_FACE_SIZE_NORM {
                continue;
            }
            results.push(DetectedFace {
                x: x1,
                y: y1,
                w,
                h,
                confidence: det.score,
                embedding: emb,
            });
        }

        Ok(results)
    }
}

fn preprocess_scrfd_letterbox(rgb: &RgbImage) -> (Vec<f32>, f32) {
    let w = rgb.width().max(1);
    let h = rgb.height().max(1);
    let im_ratio = (h as f32) / (w as f32);
    let det_size = DET_INPUT_SIZE as f32;
    let (new_w, new_h) = if im_ratio > 1.0 {
        ((det_size / im_ratio).round().max(1.0) as u32, DET_INPUT_SIZE)
    } else {
        (DET_INPUT_SIZE, (det_size * im_ratio).round().max(1.0) as u32)
    };
    let scale = (new_w as f32) / (w as f32);
    let resized = image::imageops::resize(rgb, new_w, new_h, image::imageops::FilterType::Triangle);

    let plane = (DET_INPUT_SIZE * DET_INPUT_SIZE) as usize;
    let mut nchw = vec![0.0f32; 3 * plane];
    let (r_plane, rest) = nchw.split_at_mut(plane);
    let (g_plane, b_plane) = rest.split_at_mut(plane);

    let stride_w = DET_INPUT_SIZE as usize;
    for (y, row) in resized.rows().enumerate() {
        let row_off = y * stride_w;
        for (x, px) in row.enumerate() {
            let idx = row_off + x;
            r_plane[idx] = (px[0] as f32 - 127.5) / 128.0;
            g_plane[idx] = (px[1] as f32 - 127.5) / 128.0;
            b_plane[idx] = (px[2] as f32 - 127.5) / 128.0;
        }
    }
    (nchw, scale)
}

fn decode_scrfd_outputs(
    scores_list: &[Vec<f32>],
    boxes_list: &[Vec<f32>],
    kps_list: &[Vec<f32>],
    threshold: f32,
) -> Vec<RawDetection> {
    const STRIDES: [usize; 3] = [8, 16, 32];
    const NUM_ANCHORS: usize = 2;
    let mut dets = Vec::new();

    for (idx, &stride) in STRIDES.iter().enumerate() {
        let scores = &scores_list[idx];
        let boxes = &boxes_list[idx];
        let kps = &kps_list[idx];
        let grid_w = (DET_INPUT_SIZE as usize) / stride;
        let stride_f = stride as f32;

        for (anchor_idx, &score) in scores.iter().enumerate() {
            if score < threshold || !score.is_finite() {
                continue;
            }
            let cell = anchor_idx / NUM_ANCHORS;
            let gx = (cell % grid_w) as f32;
            let gy = (cell / grid_w) as f32;
            let cx = gx * stride_f;
            let cy = gy * stride_f;

            let bi = anchor_idx * 4;
            let ki = anchor_idx * 10;
            if bi + 3 >= boxes.len() || ki + 9 >= kps.len() {
                continue;
            }

            let x1 = cx - boxes[bi] * stride_f;
            let y1 = cy - boxes[bi + 1] * stride_f;
            let x2 = cx + boxes[bi + 2] * stride_f;
            let y2 = cy + boxes[bi + 3] * stride_f;
            let landmarks = [
                (cx + kps[ki] * stride_f, cy + kps[ki + 1] * stride_f),
                (cx + kps[ki + 2] * stride_f, cy + kps[ki + 3] * stride_f),
                (cx + kps[ki + 4] * stride_f, cy + kps[ki + 5] * stride_f),
                (cx + kps[ki + 6] * stride_f, cy + kps[ki + 7] * stride_f),
                (cx + kps[ki + 8] * stride_f, cy + kps[ki + 9] * stride_f),
            ];
            dets.push(RawDetection {
                x1,
                y1,
                x2,
                y2,
                score,
                landmarks,
            });
        }
    }
    dets
}

fn nms_detections(mut dets: Vec<RawDetection>, iou_thresh: f32, max_keep: usize) -> Vec<RawDetection> {
    dets.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut keep: Vec<RawDetection> = Vec::new();
    for det in dets {
        if keep.iter().all(|k| box_iou(&det, k) <= iou_thresh) {
            keep.push(det);
            if keep.len() >= max_keep {
                break;
            }
        }
    }
    keep
}

fn box_iou(a: &RawDetection, b: &RawDetection) -> f32 {
    let ix1 = a.x1.max(b.x1);
    let iy1 = a.y1.max(b.y1);
    let ix2 = a.x2.min(b.x2);
    let iy2 = a.y2.min(b.y2);
    let inter = (ix2 - ix1).max(0.0) * (iy2 - iy1).max(0.0);
    if inter <= 0.0 {
        return 0.0;
    }
    let area_a = (a.x2 - a.x1).max(0.0) * (a.y2 - a.y1).max(0.0);
    let area_b = (b.x2 - b.x1).max(0.0) * (b.y2 - b.y1).max(0.0);
    inter / (area_a + area_b - inter).max(1e-6)
}

/// Computes the closed-form 2D similarity affine matrix mapping `src` -> `dst` `[a, b, tx; -b, a, ty]`.
pub fn estimate_similarity_transform(src: &[(f32, f32); 5], dst: &[(f32, f32); 5]) -> [f32; 6] {
    let (mut sx, mut sy, mut dx, mut dy) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
    for i in 0..5 {
        sx += src[i].0 as f64;
        sy += src[i].1 as f64;
        dx += dst[i].0 as f64;
        dy += dst[i].1 as f64;
    }
    sx /= 5.0;
    sy /= 5.0;
    dx /= 5.0;
    dy /= 5.0;

    let (mut var_src, mut num_a, mut num_b) = (0.0f64, 0.0f64, 0.0f64);
    for i in 0..5 {
        let ux = src[i].0 as f64 - sx;
        let uy = src[i].1 as f64 - sy;
        let vx = dst[i].0 as f64 - dx;
        let vy = dst[i].1 as f64 - dy;
        var_src += ux * ux + uy * uy;
        num_a += vx * ux + vy * uy;
        num_b += vy * ux - vx * uy;
    }
    if var_src < 1e-9 {
        return [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    }
    let a = num_a / var_src;
    let b = num_b / var_src;
    let tx = dx - (a * sx - b * sy);
    let ty = dy - (b * sx + a * sy);
    // Row 0: a, -b, tx ; Row 1: b, a, ty
    [a as f32, -b as f32, tx as f32, b as f32, a as f32, ty as f32]
}

fn align_and_normalize_face(rgb: &RgbImage, src_landmarks: &[(f32, f32); 5]) -> Vec<f32> {
    let m = estimate_similarity_transform(src_landmarks, &ARCFACE_DST_LANDMARKS);
    // Invert 2x2 similarity submatrix [a, -b; b, a] cleanly.
    let det = m[0] * m[4] - m[1] * m[3];
    let inv_det = if det.abs() > 1e-9 { 1.0 / det } else { 1.0 };
    let ia = m[4] * inv_det;
    let ib = -m[1] * inv_det;
    let ic = -m[3] * inv_det;
    let id = m[0] * inv_det;

    let size = REC_INPUT_SIZE as usize;
    let plane = size * size;
    let mut nchw = vec![0.0f32; 3 * plane];
    let (r_plane, rest) = nchw.split_at_mut(plane);
    let (g_plane, b_plane) = rest.split_at_mut(plane);

    let max_x = rgb.width().saturating_sub(1) as f32;
    let max_y = rgb.height().saturating_sub(1) as f32;

    for dy in 0..size {
        let vy = dy as f32 - m[5];
        for dx in 0..size {
            let ux = dx as f32 - m[2];
            let sx = (ia * ux + ib * vy).clamp(0.0, max_x);
            let sy = (ic * ux + id * vy).clamp(0.0, max_y);
            let px = bilinear_sample_rgb(rgb, sx, sy);
            let i = dy * size + dx;
            r_plane[i] = (px[0] as f32 - 127.5) / 127.5;
            g_plane[i] = (px[1] as f32 - 127.5) / 127.5;
            b_plane[i] = (px[2] as f32 - 127.5) / 127.5;
        }
    }
    nchw
}

fn bilinear_sample_rgb(rgb: &RgbImage, x: f32, y: f32) -> [f32; 3] {
    let x0 = x.floor() as u32;
    let y0 = y.floor() as u32;
    let x1 = (x0 + 1).min(rgb.width().saturating_sub(1));
    let y1 = (y0 + 1).min(rgb.height().saturating_sub(1));
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;

    let Rgb(p00) = *rgb.get_pixel(x0, y0);
    let Rgb(p10) = *rgb.get_pixel(x1, y0);
    let Rgb(p01) = *rgb.get_pixel(x0, y1);
    let Rgb(p11) = *rgb.get_pixel(x1, y1);

    let mut out = [0.0f32; 3];
    for c in 0..3 {
        let top = p00[c] as f32 * (1.0 - fx) + p10[c] as f32 * fx;
        let bot = p01[c] as f32 * (1.0 - fx) + p11[c] as f32 * fx;
        out[c] = top * (1.0 - fy) + bot * fy;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn similarity_transform_maps_template_accurately() {
        let shifted = ARCFACE_DST_LANDMARKS.map(|(x, y)| (x * 2.0 + 15.0, y * 2.0 + 30.0));
        let m = estimate_similarity_transform(&shifted, &ARCFACE_DST_LANDMARKS);
        for (i, &(sx, sy)) in shifted.iter().enumerate() {
            let px = m[0] * sx + m[1] * sy + m[2];
            let py = m[3] * sx + m[4] * sy + m[5];
            assert!((px - ARCFACE_DST_LANDMARKS[i].0).abs() < 1e-2);
            assert!((py - ARCFACE_DST_LANDMARKS[i].1).abs() < 1e-2);
        }
    }

    #[test]
    fn nms_suppresses_overlapping_boxes() {
        let lm = [(0.0, 0.0); 5];
        let a = RawDetection { x1: 10.0, y1: 10.0, x2: 50.0, y2: 50.0, score: 0.9, landmarks: lm };
        let b = RawDetection { x1: 12.0, y1: 12.0, x2: 52.0, y2: 52.0, score: 0.7, landmarks: lm };
        let c = RawDetection { x1: 200.0, y1: 200.0, x2: 240.0, y2: 240.0, score: 0.8, landmarks: lm };
        let kept = nms_detections(vec![b, c, a], 0.4, 10);
        assert_eq!(kept.len(), 2);
        assert!((kept[0].score - 0.9).abs() < 1e-6);
        assert!((kept[1].score - 0.8).abs() < 1e-6);
    }
}
