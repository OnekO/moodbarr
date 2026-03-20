use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context, Result};
use realfft::RealFftPlanner;
use symphonia::core::audio::{AudioBufferRef, Signal};
use symphonia::core::codecs::DecoderOptions;
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

use crate::builder::MoodbarBuilder;

const DEFAULT_WIDTH: usize = 1000;
const DEFAULT_BANDS: usize = 128;

// 100 ms interval in nanoseconds, matching gstfastspectrum's DEFAULT_INTERVAL.
const INTERVAL_NS: u64 = 100_000_000;

pub struct MoodbarPipeline {
    path: PathBuf,
    width: usize,
    bands: usize,
}

impl MoodbarPipeline {
    pub fn from_path(path: impl AsRef<Path>) -> Self {
        Self {
            path: path.as_ref().to_path_buf(),
            width: DEFAULT_WIDTH,
            bands: DEFAULT_BANDS,
        }
    }

    pub fn with_width(mut self, width: usize) -> Self {
        self.width = width;
        self
    }

    pub fn render(&self) -> Result<Vec<u8>> {
        let file = std::fs::File::open(&self.path)
            .with_context(|| format!("failed to open {:?}", self.path))?;
        let mss = MediaSourceStream::new(Box::new(file), Default::default());

        let mut hint = Hint::new();
        if let Some(ext) = self.path.extension().and_then(|e| e.to_str()) {
            hint.with_extension(ext);
        }

        let probed = symphonia::default::get_probe()
            .format(
                &hint,
                mss,
                &FormatOptions::default(),
                &MetadataOptions::default(),
            )
            .context("unsupported audio format")?;

        let mut format = probed.format;

        let track = format
            .tracks()
            .iter()
            .find(|t| t.codec_params.codec != symphonia::core::codecs::CODEC_TYPE_NULL)
            .ok_or_else(|| anyhow!("no audio track found"))?;

        let track_id = track.id;
        let sample_rate = track
            .codec_params
            .sample_rate
            .ok_or_else(|| anyhow!("unknown sample rate"))? as usize;
        let channels = track
            .codec_params
            .channels
            .map(|c| c.count())
            .unwrap_or(1)
            .max(1);

        let mut decoder = symphonia::default::get_codecs()
            .make(&track.codec_params, &DecoderOptions::default())
            .context("failed to create decoder")?;

        let mut builder = MoodbarBuilder::new();
        builder.init(self.bands, sample_rate);

        let mut analyzer = SpectrumAnalyzer::new(self.bands, sample_rate);

        loop {
            let packet = match format.next_packet() {
                Ok(p) => p,
                Err(SymphoniaError::IoError(e))
                    if e.kind() == std::io::ErrorKind::UnexpectedEof =>
                {
                    break
                }
                Err(SymphoniaError::ResetRequired) => {
                    decoder.reset();
                    continue;
                }
                Err(e) => return Err(e).context("error reading packet"),
            };

            if packet.track_id() != track_id {
                continue;
            }

            let decoded = match decoder.decode(&packet) {
                Ok(d) => d,
                Err(SymphoniaError::DecodeError(_)) => continue,
                Err(e) => return Err(e).context("decode error"),
            };

            let mono = to_mono_f64(&decoded, channels);
            let frames = analyzer.process(&mono);
            for frame in frames {
                builder.add_frame(&frame);
            }
        }

        Ok(builder.finish(self.width))
    }
}

// ---------------------------------------------------------------------------
// SpectrumAnalyzer — replica exacta de gstfastspectrum
// ---------------------------------------------------------------------------

struct SpectrumAnalyzer {
    bands: usize,
    nfft: usize,
    // Ring buffer de entrada (nfft muestras)
    ring: Vec<f64>,
    input_pos: usize,
    // Acumulador de potencia por banda
    magnitude_acc: Vec<f64>,
    num_frames: u64,
    num_fft: u64,
    frames_per_interval: u64,
    frames_todo: u64,
    error_per_interval: u64,
    accumulated_error: u64,
    // FFT
    fft_input: Vec<f64>,
    fft_output: Vec<realfft::num_complex::Complex<f64>>,
    fft_scratch: Vec<realfft::num_complex::Complex<f64>>,
    fft_plan: std::sync::Arc<dyn realfft::RealToComplex<f64>>,
}

impl SpectrumAnalyzer {
    fn new(bands: usize, sample_rate: usize) -> Self {
        let nfft = 2 * bands - 2; // 254 para bands=128

        let mut planner = RealFftPlanner::<f64>::new();
        let fft_plan = planner.plan_fft_forward(nfft);
        let fft_input = fft_plan.make_input_vec();
        let fft_output = fft_plan.make_output_vec();
        let fft_scratch = fft_plan.make_scratch_vec();

        // frames_per_interval = INTERVAL_NS * rate / 1_000_000_000
        // (equivalente a gst_util_uint64_scale)
        let rate = sample_rate as u64;
        let frames_per_interval = INTERVAL_NS * rate / 1_000_000_000;
        let error_per_interval = (INTERVAL_NS * rate) % 1_000_000_000;

        Self {
            bands,
            nfft,
            ring: vec![0.0; nfft],
            input_pos: 0,
            magnitude_acc: vec![0.0; bands],
            num_frames: 0,
            num_fft: 0,
            frames_per_interval,
            frames_todo: frames_per_interval,
            error_per_interval,
            accumulated_error: 0,
            fft_input,
            fft_output,
            fft_scratch,
            fft_plan,
        }
    }

    /// Procesa un slice de muestras mono y devuelve los frames completos
    /// (cada frame = Vec<f64> de `bands` magnitudes de potencia lineal).
    fn process(&mut self, samples: &[f64]) -> Vec<Vec<f64>> {
        let mut result = Vec::new();
        let nfft = self.nfft;

        for &sample in samples {
            self.ring[self.input_pos] = sample;
            self.input_pos = (self.input_pos + 1) % nfft;
            self.num_frames += 1;

            let full_fft_block = self.num_frames % nfft as u64 == 0;
            let last_chance = self.num_frames == self.frames_todo && self.num_fft == 0;

            if full_fft_block || last_chance {
                self.run_fft();
                self.num_fft += 1;
            }

            if self.num_frames == self.frames_todo {
                // Promediar y emitir
                let n = self.num_fft.max(1);
                let frame: Vec<f64> = self.magnitude_acc.iter().map(|&v| v / n as f64).collect();
                result.push(frame);

                // Reset acumulador
                self.magnitude_acc.iter_mut().for_each(|v| *v = 0.0);
                self.num_frames = 0;
                self.num_fft = 0;

                // Calcular próximo intervalo (con corrección de error de redondeo)
                self.frames_todo = self.frames_per_interval;
                if self.accumulated_error >= 1_000_000_000 {
                    self.accumulated_error -= 1_000_000_000;
                    self.frames_todo += 1;
                }
                self.accumulated_error += self.error_per_interval;
            }
        }

        result
    }

    fn run_fft(&mut self) {
        let nfft = self.nfft;
        // Desrotar el ring buffer al fft_input
        for i in 0..nfft {
            self.fft_input[i] = self.ring[(self.input_pos + i) % nfft];
        }

        let _ = self.fft_plan.process_with_scratch(
            &mut self.fft_input,
            &mut self.fft_output,
            &mut self.fft_scratch,
        );

        let norm = (nfft * nfft) as f64;
        for i in 0..self.bands {
            let re = self.fft_output[i].re;
            let im = self.fft_output[i].im;
            self.magnitude_acc[i] += (re * re + im * im) / norm;
        }
    }
}

// ---------------------------------------------------------------------------
// Conversión de AudioBufferRef a mono f64
// ---------------------------------------------------------------------------

fn to_mono_f64(buf: &AudioBufferRef, channels: usize) -> Vec<f64> {
    match buf {
        AudioBufferRef::F32(b) => {
            let frames = b.frames();
            (0..frames)
                .map(|f| {
                    let sum: f32 = (0..channels).map(|c| b.chan(c)[f]).sum();
                    sum as f64 / channels as f64
                })
                .collect()
        }
        AudioBufferRef::F64(b) => {
            let frames = b.frames();
            (0..frames)
                .map(|f| {
                    let sum: f64 = (0..channels).map(|c| b.chan(c)[f]).sum();
                    sum / channels as f64
                })
                .collect()
        }
        AudioBufferRef::S16(b) => {
            let frames = b.frames();
            (0..frames)
                .map(|f| {
                    let sum: i32 = (0..channels).map(|c| b.chan(c)[f] as i32).sum();
                    sum as f64 / (channels as f64 * 32768.0)
                })
                .collect()
        }
        AudioBufferRef::S24(b) => {
            let frames = b.frames();
            (0..frames)
                .map(|f| {
                    let sum: i32 = (0..channels).map(|c| b.chan(c)[f].0).sum();
                    sum as f64 / (channels as f64 * 8_388_608.0)
                })
                .collect()
        }
        AudioBufferRef::S32(b) => {
            let frames = b.frames();
            (0..frames)
                .map(|f| {
                    let sum: i64 = (0..channels).map(|c| b.chan(c)[f] as i64).sum();
                    sum as f64 / (channels as f64 * 2_147_483_648.0)
                })
                .collect()
        }
        AudioBufferRef::U8(b) => {
            let frames = b.frames();
            (0..frames)
                .map(|f| {
                    let sum: i32 = (0..channels).map(|c| b.chan(c)[f] as i32 - 128).sum();
                    sum as f64 / (channels as f64 * 128.0)
                })
                .collect()
        }
        _ => vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn silence(n: usize) -> Vec<f64> {
        vec![0.0; n]
    }

    fn sine(freq: f64, rate: usize, n: usize) -> Vec<f64> {
        (0..n)
            .map(|i| (2.0 * std::f64::consts::PI * freq * i as f64 / rate as f64).sin())
            .collect()
    }

    // -----------------------------------------------------------------------
    // SpectrumAnalyzer — conteo de frames
    // -----------------------------------------------------------------------

    #[test]
    fn frame_count_10s_at_44100hz() {
        // 44100 * 100ms = 4410 frames/interval → 10 s = exactamente 100 frames
        let mut a = SpectrumAnalyzer::new(128, 44100);
        let frames = a.process(&silence(44100 * 10));
        assert_eq!(frames.len(), 100);
    }

    #[test]
    fn frame_count_10s_at_48000hz() {
        let mut a = SpectrumAnalyzer::new(128, 48000);
        let frames = a.process(&silence(48000 * 10));
        assert_eq!(frames.len(), 100);
    }

    #[test]
    fn frame_count_1s_equals_10() {
        let mut a = SpectrumAnalyzer::new(128, 44100);
        let frames = a.process(&silence(44100));
        assert_eq!(frames.len(), 10);
    }

    // -----------------------------------------------------------------------
    // SpectrumAnalyzer — estructura de los frames
    // -----------------------------------------------------------------------

    #[test]
    fn frame_length_equals_bands() {
        let mut a = SpectrumAnalyzer::new(128, 44100);
        for frame in a.process(&silence(44100)) {
            assert_eq!(frame.len(), 128);
        }
    }

    #[test]
    fn magnitudes_are_non_negative() {
        let mut a = SpectrumAnalyzer::new(128, 44100);
        for frame in a.process(&sine(440.0, 44100, 44100)) {
            assert!(frame.iter().all(|&v| v >= 0.0), "negative magnitude found");
        }
    }

    #[test]
    fn silence_gives_near_zero_magnitudes() {
        let mut a = SpectrumAnalyzer::new(128, 44100);
        for frame in a.process(&silence(44100)) {
            for &v in frame.iter() {
                assert!(v < 1e-30, "expected ~0 for silence, got {v}");
            }
        }
    }

    // -----------------------------------------------------------------------
    // SpectrumAnalyzer — consistencia al procesar en trozos
    // -----------------------------------------------------------------------

    #[test]
    fn processing_in_chunks_matches_single_batch() {
        let samples = sine(440.0, 44100, 44100);

        let mut a1 = SpectrumAnalyzer::new(128, 44100);
        let all_at_once = a1.process(&samples);

        let mut a2 = SpectrumAnalyzer::new(128, 44100);
        let mut in_chunks: Vec<Vec<f64>> = Vec::new();
        for chunk in samples.chunks(1024) {
            in_chunks.extend(a2.process(chunk));
        }

        assert_eq!(all_at_once.len(), in_chunks.len());
        for (f1, f2) in all_at_once.iter().zip(in_chunks.iter()) {
            for (&v1, &v2) in f1.iter().zip(f2.iter()) {
                assert_eq!(v1, v2, "chunk vs batch mismatch");
            }
        }
    }

    // -----------------------------------------------------------------------
    // SpectrumAnalyzer — localización de energía por frecuencia
    // -----------------------------------------------------------------------

    // Suma de energía en los N primeros bins FFT de todos los frames.
    fn total_energy_in_bins(frames: &[Vec<f64>], start: usize, end: usize) -> f64 {
        frames.iter().flat_map(|f| f[start..end].iter()).sum()
    }

    #[test]
    fn sine_500hz_energy_concentrated_in_low_bins() {
        // 500 Hz → nfft=254, rate=44100 → bin ≈ 500*254/44100 ≈ 2.9 → bins 2–3
        let mut a = SpectrumAnalyzer::new(128, 44100);
        let frames = a.process(&sine(500.0, 44100, 44100 * 3));

        let low = total_energy_in_bins(&frames, 0, 8); // bins 0-7   (< ~1.2 kHz)
        let high = total_energy_in_bins(&frames, 40, 80); // bins 40-79 (> ~7 kHz)

        assert!(
            low > high * 1000.0,
            "500 Hz should have much more energy in low bins: low={low:.2e} high={high:.2e}"
        );
    }

    #[test]
    fn sine_8000hz_energy_concentrated_in_high_bins() {
        // 8000 Hz → bin ≈ 8000*254/44100 ≈ 46
        let mut a = SpectrumAnalyzer::new(128, 44100);
        let frames = a.process(&sine(8000.0, 44100, 44100 * 3));

        let low = total_energy_in_bins(&frames, 0, 8); // bins 0-7
        let high = total_energy_in_bins(&frames, 40, 55); // bins 40-54 (around bin 46)

        assert!(
            high > low * 100.0,
            "8000 Hz should have much more energy in high bins: high={high:.2e} low={low:.2e}"
        );
    }

    // -----------------------------------------------------------------------
    // SpectrumAnalyzer — cálculo de frames_per_interval
    // -----------------------------------------------------------------------

    #[test]
    fn frames_per_interval_at_44100() {
        let a = SpectrumAnalyzer::new(128, 44100);
        assert_eq!(a.frames_per_interval, 4410);
        assert_eq!(a.error_per_interval, 0);
    }

    #[test]
    fn frames_per_interval_at_48000() {
        let a = SpectrumAnalyzer::new(128, 48000);
        assert_eq!(a.frames_per_interval, 4800);
        assert_eq!(a.error_per_interval, 0);
    }
}
