use std::fs;
use std::path::{Path, PathBuf};

use moodbar::pipeline::MoodbarPipeline;
fn write_wav(path: &Path, sample_rate: u32, samples: &[f32]) {
    let n_samples = samples.len() as u32;
    let data_bytes = n_samples * 2; // 16-bit = 2 bytes por muestra
    let mut out = Vec::with_capacity(44 + data_bytes as usize);

    // RIFF
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    out.extend_from_slice(b"WAVE");

    // fmt chunk
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes()); // chunk size
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&sample_rate.to_le_bytes()); // sample rate
    out.extend_from_slice(&(sample_rate * 2).to_le_bytes()); // byte rate
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample

    // data chunk
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());
    for &s in samples {
        let s16 = (s.clamp(-1.0, 1.0) * 32767.0) as i16;
        out.extend_from_slice(&s16.to_le_bytes());
    }
    std::fs::write(path, out).expect("failed to write test WAV");
}

fn silence(n: usize) -> Vec<f32> {
    vec![0.0; n]
}

//
// Genera una onda sinusoidal a x Hz con amplitud modulada en amplitud por una onda más lenta
// (mod_freq), de modo que los frames varíen lo suficiente para que la normalización produzca
// colores visibles.
fn am_sine(freq: f32, rate: u32, secs: f32, mod_freq: f32) -> Vec<f32> {
    let n = (rate as f32 * secs) as usize;
    (0..n)
        .map(|i| {
            let t = i as f32 / rate as f32;
            let env = 0.5 + 0.5 * (2.0 * std::f32::consts::PI * mod_freq * t).sin();
            env * (2.0 * std::f32::consts::PI * freq * t).sin() * 0.5
        })
        .collect()
}

// Ruido pseudoaleatorio
fn pseudo_noise(n: usize) -> Vec<f32> {
    let mut state: u64 = 0xDEAD_BEEF_1234_5678;
    (0..n)
        .map(|_| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 33) as f32 / u32::MAX as f32 * 2.0 - 1.0
        })
        .collect()
}

fn tmp(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("moodbar_test_{name}"))
}

#[test]
fn missing_file_returns_error() {
    let result = MoodbarPipeline::from_path("/nonexistent/path/file.wav").render();
    assert!(result.is_err(), "expected error for missing file");
}

#[test]
fn output_size_equals_width_times_three() {
    let path = tmp("size.wav");
    write_wav(&path, 44100, &pseudo_noise(44100 * 3));
    let data = MoodbarPipeline::from_path(&path).render().unwrap();
    assert_eq!(data.len(), 1000 * 3);
}

#[test]
fn custom_width_is_respected() {
    let path = tmp("custom_width.wav");
    write_wav(&path, 44100, &pseudo_noise(44100 * 3));
    for &width in &[50usize, 200, 500] {
        let data = MoodbarPipeline::from_path(&path)
            .with_width(width)
            .render()
            .unwrap();
        assert_eq!(data.len(), width * 3, "width={width}");
    }
}

#[test]
fn short_file_still_produces_full_width() {
    // Archivo de solo 1 segundo -> el builder escala a 1000 píxeles igualmente
    let path = tmp("short.wav");
    write_wav(&path, 44100, &pseudo_noise(44100));
    let data = MoodbarPipeline::from_path(&path).render().unwrap();
    assert_eq!(data.len(), 1000 * 3);
}

#[test]
fn silence_produces_all_black() {
    let path = tmp("silence.wav");
    write_wav(&path, 44100, &silence(44100 * 5));
    let data = MoodbarPipeline::from_path(&path).render().unwrap();
    assert!(
        data.iter().all(|&b| b == 0),
        "silence should produce a fully black moodbar"
    );
}

#[test]
fn noise_produces_nonblack_moodbar() {
    let path = tmp("noise.wav");
    write_wav(&path, 44100, &pseudo_noise(44100 * 5));
    let data = MoodbarPipeline::from_path(&path).render().unwrap();
    let nonblack = data
        .chunks(3)
        .filter(|px| px.iter().any(|&v| v > 0))
        .count();
    assert!(
        nonblack > 900,
        "noise should produce mostly non-black pixels, got {nonblack}/1000"
    );
}

#[test]
fn noise_uses_all_three_channels() {
    let path = tmp("noise_channels.wav");
    write_wav(&path, 44100, &pseudo_noise(44100 * 5));
    let data = MoodbarPipeline::from_path(&path).render().unwrap();

    let has_r = data.iter().step_by(3).any(|&v| v > 0);
    let has_g = data.iter().skip(1).step_by(3).any(|&v| v > 0);
    let has_b = data.iter().skip(2).step_by(3).any(|&v| v > 0);

    assert!(has_r, "noise should produce red pixels");
    assert!(has_g, "noise should produce green pixels");
    assert!(has_b, "noise should produce blue pixels");
}

fn channel_sums(data: &[u8]) -> (u64, u64, u64) {
    let r: u64 = data.iter().step_by(3).map(|&v| v as u64).sum();
    let g: u64 = data.iter().skip(1).step_by(3).map(|&v| v as u64).sum();
    let b: u64 = data.iter().skip(2).step_by(3).map(|&v| v as u64).sum();
    (r, g, b)
}

#[test]
fn low_frequency_signal_activates_red_more_than_blue() {
    // 300 Hz AM-modulado → Bark bands bajas (R)
    let path = tmp("low_freq.wav");
    write_wav(&path, 44100, &am_sine(300.0, 44100, 10.0, 0.3));
    let data = MoodbarPipeline::from_path(&path).render().unwrap();
    let (r, _g, b) = channel_sums(&data);
    assert!(r > b, "300 Hz signal: R({r}) should exceed B({b})");
}

#[test]
fn different_frequencies_produce_different_modbars() {
    let path_low = tmp("freq_diff_low.wav");
    let path_high = tmp("freq_diff_high.wav");
    write_wav(&path_low, 44100, &am_sine(300.0, 44100, 10.0, 0.3));
    write_wav(&path_high, 44100, &am_sine(10_000.0, 44100, 10.0, 0.3));

    let data_low = MoodbarPipeline::from_path(&path_low).render().unwrap();
    let data_high = MoodbarPipeline::from_path(&path_high).render().unwrap();

    assert_ne!(
        data_low, data_high,
        "300 Hz and 10 kHz signals should produce different modbars"
    );
}

#[test]
fn show_mood_file_reads_pixels_directly() {
    let wav = tmp("show_mood_src.wav");
    let mood = tmp("show_mood_src.mood");
    write_wav(&wav, 44100, &pseudo_noise(44100 * 3));

    let rendered = MoodbarPipeline::from_path(&wav).render().unwrap();
    fs::write(&mood, &rendered).unwrap();

    let from_file = fs::read(&mood).unwrap();
    assert_eq!(rendered, from_file);
    assert_eq!(from_file.len() % 3, 0);
}

#[test]
fn output_is_deterministic() {
    let path = tmp("deterministic.wav");
    write_wav(&path, 44100, &pseudo_noise(44100 * 3));
    let a = MoodbarPipeline::from_path(&path).render().unwrap();
    let b = MoodbarPipeline::from_path(&path).render().unwrap();
    assert_eq!(a, b, "same input should always produce same output");
}
