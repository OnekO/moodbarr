use std::cmp;
use std::f64;

const BARK_BANDS: [i32; 24] = [
    100, 200, 300, 400, 510, 630, 770, 920, 1080, 1270, 1480, 1720, 2000, 2320, 2700, 3150, 3700,
    4400, 5300, 6400, 7700, 9500, 12000, 15500,
];
const BARK_BAND_COUNT: usize = BARK_BANDS.len();

#[derive(Clone, Copy, Debug)]
struct Rgb {
    r: f64,
    g: f64,
    b: f64,
}

impl Default for Rgb {
    fn default() -> Self {
        Self {
            r: 0.0,
            g: 0.0,
            b: 0.0,
        }
    }
}

pub struct MoodbarBuilder {
    barkband_table: Vec<usize>,
    bands: usize,
    rate_hz: usize,
    frames: Vec<Rgb>,
}

impl MoodbarBuilder {
    pub fn new() -> Self {
        Self {
            barkband_table: Vec::new(),
            bands: 0,
            rate_hz: 0,
            frames: Vec::new(),
        }
    }

    pub fn init(&mut self, bands: usize, rate_hz: usize) {
        self.bands = bands.max(1);
        self.rate_hz = rate_hz.max(1);
        self.barkband_table.clear();
        self.barkband_table.reserve(self.bands + 1);

        let mut barkband = 0;
        for i in 0..=self.bands {
            if barkband < BARK_BAND_COUNT - 1 && self.band_frequency(i) >= BARK_BANDS[barkband] {
                barkband += 1;
            }
            self.barkband_table.push(barkband);
        }

        self.frames.clear();
    }

    fn band_frequency(&self, band: usize) -> i32 {
        let numerator = ((self.rate_hz / 2) * band) + self.rate_hz / 4;
        (numerator / self.bands) as i32
    }

    pub fn add_frame(&mut self, magnitudes: &[f64]) {
        if magnitudes.len() > self.barkband_table.len() {
            return;
        }

        let mut bands = [0.0f64; BARK_BAND_COUNT];
        for (i, &magnitude) in magnitudes
            .iter()
            .enumerate()
            .take(self.barkband_table.len())
        {
            let index = self.barkband_table[i];
            if index < bands.len() {
                bands[index] += magnitude;
            }
        }

        let mut rgb = [0.0f64; 3];
        for (i, value) in bands.iter().enumerate() {
            let bucket = (i * 3) / BARK_BAND_COUNT;
            rgb[bucket] += value * value;
        }

        self.frames.push(Rgb {
            r: rgb[0].sqrt(),
            g: rgb[1].sqrt(),
            b: rgb[2].sqrt(),
        });
    }

    fn normalize_component(&mut self, component: Component) {
        if self.frames.is_empty() {
            return;
        }

        let vals: Vec<f64> = self.frames.iter().map(|rgb| component.get(rgb)).collect();
        let mut mini = vals[0];
        let mut maxi = vals[0];
        for &value in vals.iter().skip(1) {
            if value < mini {
                mini = value;
            } else if value > maxi {
                maxi = value;
            }
        }

        let mut avg = 0.0;
        let mut count = 0usize;
        for &value in vals.iter() {
            if value != mini && value != maxi {
                avg += value;
                count += 1;
            }
        }
        let avg = if count > 0 {
            avg / vals.len() as f64
        } else {
            (mini + maxi) / 2.0
        };

        let mut upper_sum = 0.0;
        let mut upper_count = 0usize;
        let mut lower_sum = 0.0;
        let mut lower_count = 0usize;
        for &value in vals.iter() {
            if value != mini && value != maxi {
                if value > avg {
                    upper_sum += value;
                    upper_count += 1;
                } else {
                    lower_sum += value;
                    lower_count += 1;
                }
            }
        }

        let higher_threshold = if upper_count > 0 {
            upper_sum / upper_count as f64
        } else {
            avg
        };
        let lower_threshold = if lower_count > 0 {
            lower_sum / lower_count as f64
        } else {
            avg
        };

        let mut upper_upper_sum = 0.0;
        let mut upper_upper_count = 0usize;
        let mut lower_lower_sum = 0.0;
        let mut lower_lower_count = 0usize;
        for &value in vals.iter() {
            if value != mini && value != maxi {
                if value > higher_threshold {
                    upper_upper_sum += value;
                    upper_upper_count += 1;
                } else if value < lower_threshold {
                    lower_lower_sum += value;
                    lower_lower_count += 1;
                }
            }
        }

        let upper_upper_avg = if upper_upper_count > 0 {
            upper_upper_sum / upper_upper_count as f64
        } else {
            higher_threshold
        };
        let lower_lower_avg = if lower_lower_count > 0 {
            lower_lower_sum / lower_lower_count as f64
        } else {
            lower_threshold
        };

        let mini = f64::max(avg + (lower_threshold - avg) * 2.0, lower_lower_avg);
        let maxi = f64::min(avg + (higher_threshold - avg) * 2.0, upper_upper_avg);
        let delta = if (maxi - mini).abs() < f64::EPSILON {
            1.0
        } else {
            maxi - mini
        };

        for rgb in &mut self.frames {
            let value = component.get(rgb);
            let normalized = if value.is_finite() {
                (value - mini) / delta
            } else {
                0.0
            };
            component.set(rgb, normalized.clamp(0.0, 1.0));
        }
    }

    pub fn finish(&mut self, width: usize) -> Vec<u8> {
        let mut ret = vec![0u8; width.saturating_mul(3)];
        if self.frames.is_empty() {
            return ret;
        }

        self.normalize_component(Component::Red);
        self.normalize_component(Component::Green);
        self.normalize_component(Component::Blue);

        let frames = self.frames.len();
        for i in 0..width {
            let start = (i * frames) / width;
            let mut end = ((i + 1) * frames) / width;
            if end == start {
                end = cmp::min(start + 1, frames);
            }

            let mut rgb = Rgb::default();
            for frame in &self.frames[start..end] {
                rgb.r += frame.r * 255.0;
                rgb.g += frame.g * 255.0;
                rgb.b += frame.b * 255.0;
            }

            let count = cmp::max(end - start, 1);
            let offset = i * 3;
            ret[offset] = (rgb.r / count as f64).clamp(0.0, 255.0) as u8;
            ret[offset + 1] = (rgb.g / count as f64).clamp(0.0, 255.0) as u8;
            ret[offset + 2] = (rgb.b / count as f64).clamp(0.0, 255.0) as u8;
        }

        ret
    }
}

#[derive(Clone, Copy)]
enum Component {
    Red,
    Green,
    Blue,
}

impl Component {
    fn get(&self, rgb: &Rgb) -> f64 {
        match self {
            Component::Red => rgb.r,
            Component::Green => rgb.g,
            Component::Blue => rgb.b,
        }
    }

    fn set(&self, rgb: &mut Rgb, value: f64) {
        match self {
            Component::Red => rgb.r = value,
            Component::Green => rgb.g = value,
            Component::Blue => rgb.b = value,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_frame(offset: f64) -> Vec<f64> {
        (0..BARK_BAND_COUNT)
            .map(|i| offset + i as f64 * 0.25)
            .collect()
    }

    #[test]
    fn finish_without_frames_returns_zeroed_buffer() {
        let mut builder = MoodbarBuilder::new();
        builder.init(16, 22050);
        let data = builder.finish(5);
        assert_eq!(data.len(), 5 * 3);
        assert!(data.iter().all(|&value| value == 0));
    }

    #[test]
    fn finish_with_frames_yields_non_zero_pixels() {
        let mut builder = MoodbarBuilder::new();
        builder.init(24, 44100);
        for i in 0..6 {
            let frame = sample_frame(i as f64);
            builder.add_frame(&frame);
        }

        let data = builder.finish(10);
        assert_eq!(data.len(), 30);
        assert!(data.chunks(3).all(|chunk| chunk.len() == 3));
        assert!(data.iter().any(|&value| value > 0));
    }

    #[test]
    fn finish_with_zero_width_produces_empty_data() {
        let mut builder = MoodbarBuilder::new();
        builder.init(24, 48000);
        builder.add_frame(&sample_frame(1.0));
        let data = builder.finish(0);
        assert!(data.is_empty());
    }

    #[test]
    fn init_normalizes_zero_bands_and_rate() {
        let mut builder = MoodbarBuilder::new();
        builder.init(0, 0);
        assert!(builder.bands >= 1);
        assert!(builder.rate_hz >= 1);
        assert_eq!(builder.barkband_table.len(), builder.bands + 1);
    }

    #[test]
    fn add_frame_skips_inputs_that_are_too_long() {
        let mut builder = MoodbarBuilder::new();
        builder.init(10, 44100);
        let too_long = vec![1.0; builder.barkband_table.len() + 3];
        builder.add_frame(&too_long);
        assert!(builder.frames.is_empty());

        let valid_input = vec![1.0; builder.barkband_table.len()];
        builder.add_frame(&valid_input);
        assert_eq!(builder.frames.len(), 1);
    }

    #[test]
    fn normalize_component_clamps_values_between_zero_and_one() {
        let mut builder = MoodbarBuilder::new();
        builder.frames = vec![
            Rgb {
                r: -100.0,
                g: 0.0,
                b: 0.0,
            },
            Rgb {
                r: 0.0,
                g: 0.0,
                b: 0.0,
            },
            Rgb {
                r: 200.0,
                g: 0.0,
                b: 0.0,
            },
        ];
        builder.normalize_component(Component::Red);
        for frame in &builder.frames {
            assert!(frame.r >= 0.0 && frame.r <= 1.0);
            assert!(frame.r.is_finite());
        }
    }

    #[test]
    fn barkband_table_is_monotonically_nondecreasing() {
        let mut builder = MoodbarBuilder::new();
        builder.init(128, 44100);
        let table = &builder.barkband_table;
        for w in table.windows(2) {
            assert!(w[1] >= w[0], "table decreased: {} -> {}", w[0], w[1]);
        }
    }

    #[test]
    fn barkband_table_length_is_bands_plus_one() {
        for &(bands, rate) in &[(128, 44100), (64, 48000), (256, 22050)] {
            let mut builder = MoodbarBuilder::new();
            builder.init(bands, rate);
            assert_eq!(builder.barkband_table.len(), builder.bands + 1);
        }
    }

    #[test]
    fn output_size_matches_requested_width() {
        let mut builder = MoodbarBuilder::new();
        builder.init(128, 44100);
        for i in 0..10 {
            builder.add_frame(&sample_frame(i as f64));
        }
        for &width in &[1, 10, 100, 1000] {
            let data = builder.finish(width);
            assert_eq!(data.len(), width * 3, "width={width}");
        }
    }

    // Construye frames con energía solo en el FFT band indicado, con
    // amplitud creciente para que la normalización tenga varianza suficiente.
    fn frames_with_energy_at_band(band: usize, count: usize) -> (MoodbarBuilder, usize) {
        let mut builder = MoodbarBuilder::new();
        builder.init(128, 44100);
        let len = builder.barkband_table.len();
        for i in 0..count {
            let mut magnitudes = vec![0.0f64; len];
            magnitudes[band] = (i as f64 + 1.0) * 0.1;
            builder.add_frame(&magnitudes);
        }
        (builder, count)
    }

    fn channel_averages(data: &[u8], n: usize) -> (f64, f64, f64) {
        let n = n as f64;
        let r = data.iter().step_by(3).map(|&v| v as f64).sum::<f64>() / n;
        let g = data
            .iter()
            .skip(1)
            .step_by(3)
            .map(|&v| v as f64)
            .sum::<f64>()
            / n;
        let b = data
            .iter()
            .skip(2)
            .step_by(3)
            .map(|&v| v as f64)
            .sum::<f64>()
            / n;
        (r, g, b)
    }

    #[test]
    fn low_fft_band_signal_dominates_red_channel() {
        // FFT band 2 ≈ 430 Hz → Bark band 2 → RGB bucket 0 (R)
        let (mut builder, n) = frames_with_energy_at_band(2, 15);
        let data = builder.finish(n);
        let (r, g, b) = channel_averages(&data, n);
        assert!(
            r > g,
            "R({r:.1}) should exceed G({g:.1}) for low-freq signal"
        );
        assert!(
            r > b,
            "R({r:.1}) should exceed B({b:.1}) for low-freq signal"
        );
    }

    #[test]
    fn high_fft_band_signal_dominates_blue_channel() {
        // FFT band 100 ≈ 17 kHz → Bark band 23 → RGB bucket 2 (B)
        let (mut builder, n) = frames_with_energy_at_band(100, 15);
        let data = builder.finish(n);
        let (r, g, b) = channel_averages(&data, n);
        assert!(
            b > r,
            "B({b:.1}) should exceed R({r:.1}) for high-freq signal"
        );
        assert!(
            b > g,
            "B({b:.1}) should exceed G({g:.1}) for high-freq signal"
        );
    }
}
