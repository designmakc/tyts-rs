//! Without headphones the microphone hears the others. That is silenced before anything is recognized: it fills the pauses
//! between my phrases, and then a stretch of speech is of two people, maybe in two languages.

use std::f32::consts::PI;
use std::ops::Range;

use tyts_speech::RATE;

/// Loudness is weighed 100 times a second.
const STEP: usize = RATE as usize / 100;
/// The loudspeakers' sound may take so long to reach the microphone: 0.6 s.
const LATEST: usize = 60;
/// An echo is told by the second: I may say a word over a long speech of theirs.
const WINDOW: usize = 100;
/// Too short to tell: 0.2 s.
const SHORTEST: usize = 20;
/// An echo gets louder and quieter with their sound so closely. Of 106 seconds of synthetic voices this finds 97 with the
/// echo alone, and takes for one 1 where I speak over it as loud as they do, 3 where no louder than the echo. The old
/// Tyts asked for 0.9, but of a whole stretch.
const FOLLOWS: f32 = 0.85;
/// What is quieter is silence: a computer's own is absolute, and a room's never.
const SILENCE: f32 = 1e-3;
/// An echo is no louder than their sound.
const LOUDEST: f32 = 1.1;

/// Inside of such a second my voice stands out of the echo by so much on average over the bands, as a logarithm. On the
/// voices it was chosen with, the first short answer was lost at 1.1.
const STANDS_OUT: f32 = 0.8;
/// For so long: 60 ms.
const NEAR: usize = 6;
/// The quiet beginning and end of a word are kept with it: 0.12 s.
const MARGIN: usize = 12;
/// How much of the sound is left in a room after 10 ms.
const FADES: f32 = 0.8;
/// What a band with less power has is noise.
const NOISE: f32 = 1e-3;
/// How many times the expected echo is taken away: in a single place it is often louder than on average. On ten minutes of
/// a synthetic call 2 left more of it under my words, and the model understood fewer of them.
const TAKEN: f32 = 4.0;
/// And this much of the power always stays: what is taken out clean rings.
const LEFT: f32 = 0.01;
/// Bands of pitch, from 100 to 7000 Hz, each wider than the last in the same proportion.
const BANDS: usize = 16;
type Bands = [f32; BANDS];

/// Silences in `mine` what is only the echo of `theirs`, and takes the echo out from under my voice; both sounds begin at
/// the same moment. Where it is not sure that I am silent, the sound stays. `speech`: where there is speech in `theirs`.
pub(crate) fn mute_echo(mine: &mut [f32], theirs: &[f32], speech: &[Range<usize>]) {
    let (my, their) = (loudness(mine), loudness(theirs));
    let fft = Fft::new();
    let mut cleaned = Vec::new();
    for stretch in speech {
        let stretch = stretch.start / STEP..(stretch.end / STEP).min(their.len());
        if stretch.len() < SHORTEST {
            continue;
        }
        // The way is as long all through a stretch, so all of it tells how long.
        let late = (0..=LATEST)
            .filter_map(|late| {
                let my = my.get(stretch.start + late..stretch.end + late)?;
                Some((late, alike(my, &their[stretch.clone()])))
            })
            .max_by(|a, b| a.1.total_cmp(&b.1));
        let Some((late, _)) = late else { continue };
        let mut echo = vec![false; stretch.len()];
        for window in windows(stretch.clone()) {
            let (my, their) = (
                &my[window.start + late..window.end + late],
                &their[window.clone()],
            );
            if alike(my, their) >= FOLLOWS && median(my) - median(their) <= LOUDEST.ln() {
                echo[window.start - stretch.start..window.end - stretch.start].fill(true);
            }
        }
        if echo.contains(&true) {
            let sound = without_echo(&fft, &mine[late * STEP..], theirs, stretch.clone(), &echo);
            cleaned.push(((stretch.start + late) * STEP, sound));
        }
    }
    for (at, sound) in cleaned {
        mine[at..at + sound.len()].copy_from_slice(&sound);
    }
}

/// `stretch` of `mine` without the echo; in both sounds it is at the same time here. `echo`: the steps of the seconds that
/// are alike, where the echo is weighed. A short word of mine changes little in the loudness of such a second, but it has
/// its own pitch and sounds, and stands out in some of the bands. The steps without one are silenced.
fn without_echo(
    fft: &Fft,
    mine: &[f32],
    theirs: &[f32],
    stretch: Range<usize>,
    echo: &[bool],
) -> Vec<f32> {
    let steps: Vec<Step> = stretch
        .clone()
        .map(|step| fft.step(mine, theirs, step))
        .collect();
    // What the walls send back dies away.
    let mut left = [0.0f32; BINS];
    let their: Vec<[f32; BINS]> = steps
        .iter()
        .map(|step| {
            for (left, their) in left.iter_mut().zip(&step.their) {
                *left = their.max(*left * FADES);
            }
            left
        })
        .collect();
    let bands: Vec<[Bands; 2]> = steps
        .iter()
        .zip(&their)
        .map(|(step, their)| {
            let my = step.mine.map(|(re, im)| re * re + im * im);
            [fft.bands(&my), fft.bands(their)]
        })
        .collect();
    // How much of each band comes back: the middle one of the loud steps.
    let share: Bands = std::array::from_fn(|band| {
        let alike = || {
            bands
                .iter()
                .zip(echo)
                .filter(|(_, echo)| **echo)
                .map(|(b, _)| (b[0][band], b[1][band]))
        };
        let loudest = alike().map(|(_, their)| their).fold(0.0, f32::max);
        let shares: Vec<f32> = alike()
            .filter(|(_, their)| *their > loudest * 0.01)
            .map(|(my, their)| my / their)
            .collect();
        if shares.is_empty() {
            1.0
        } else {
            median(&shares)
        }
    });

    let more: Vec<f32> = bands
        .iter()
        .map(|[my, their]| {
            let more =
                |band: usize| ((my[band] + NOISE) / (their[band] * share[band] + NOISE)).ln();
            (0..BANDS)
                .map(|band| more(band).clamp(0.0, 3.0))
                .sum::<f32>()
                / BANDS as f32
        })
        .collect();
    let mut over = vec![false; more.len()];
    for (i, near) in more.windows(NEAR).enumerate() {
        if near.iter().sum::<f32>() / NEAR as f32 > STANDS_OUT {
            over[i.saturating_sub(MARGIN)..(i + NEAR + MARGIN).min(more.len())].fill(true);
        }
    }

    // The steps overlap: every sample is put together of some, weighed as they were cut out.
    let mut sound = vec![0.0; stretch.len() * STEP + SIZE];
    let mut weight = vec![0.0; sound.len()];
    for (i, (mut step, their)) in steps.into_iter().zip(&their).enumerate() {
        for (bin, (re, im)) in step.mine.iter_mut().enumerate() {
            let power = *re * *re + *im * *im;
            let echo = their[bin] * share[fft.band_of[bin]] * TAKEN;
            let keep = (1.0 - echo / (power + 1e-9)).max(LEFT).sqrt();
            (*re, *im) = (*re * keep, *im * keep);
        }
        let back = fft.back(&step.mine);
        for (j, (sample, w)) in back.iter().zip(&fft.window).enumerate() {
            sound[i * STEP + j] += sample * w;
            weight[i * STEP + j] += w * w;
        }
    }
    let first = stretch.start * STEP;
    let shift = SIZE / 2 - STEP / 2;
    (0..stretch.len() * STEP)
        .map(
            |i| match (echo[i / STEP] && !over[i / STEP], weight[i + shift]) {
                (true, _) => 0.0,
                // At the very ends too few steps meet.
                (_, weight) if weight < 1.0 => mine[first + i],
                (_, weight) => sound[i + shift] / weight,
            },
        )
        .collect()
}

/// Samples weighed at once: 32 ms.
const SIZE: usize = 512;
const BINS: usize = SIZE / 2 + 1;

/// 32 ms around the middle of a step, by pitch.
struct Step {
    mine: [(f32, f32); BINS],
    /// The power.
    their: [f32; BINS],
}

/// The Fourier transform.
struct Fft {
    turns: Vec<(f32, f32)>,
    window: Vec<f32>,
    band_of: [usize; BINS],
}

impl Fft {
    fn new() -> Fft {
        let angle = |i: usize| 2.0 * PI * i as f32 / SIZE as f32;
        let band = |bin: usize| {
            let pitch = bin as f32 * RATE as f32 / SIZE as f32;
            ((pitch / 100.0).max(1.0).ln() / 70f32.ln() * BANDS as f32) as usize
        };
        Fft {
            turns: (0..SIZE / 2)
                .map(|i| (angle(i).cos(), -angle(i).sin()))
                .collect(),
            window: (0..SIZE).map(|i| 0.5 - 0.5 * angle(i).cos()).collect(),
            band_of: std::array::from_fn(|bin| band(bin).min(BANDS - 1)),
        }
    }

    /// Both sounds go through one transform.
    fn step(&self, mine: &[f32], theirs: &[f32], step: usize) -> Step {
        let from = (step * STEP + STEP / 2) as isize - (SIZE / 2) as isize;
        let mut x = [(0.0, 0.0); SIZE];
        for (i, (x, w)) in x.iter_mut().zip(&self.window).enumerate() {
            let at = usize::try_from(from + i as isize).ok();
            let sample = |sound: &[f32]| at.and_then(|at| sound.get(at)).map_or(0.0, |s| s * w);
            *x = (sample(mine), sample(theirs));
        }
        self.turn(&mut x);
        // Of two real sounds in one: the even part is the first, the odd one the second.
        let pair = |k: usize| (x[k], x[(SIZE - k) % SIZE]);
        Step {
            mine: std::array::from_fn(|k| {
                let (a, b) = pair(k);
                ((a.0 + b.0) / 2.0, (a.1 - b.1) / 2.0)
            }),
            their: std::array::from_fn(|k| {
                let (a, b) = pair(k);
                ((a.1 + b.1).powi(2) + (b.0 - a.0).powi(2)) / 4.0
            }),
        }
    }

    /// The sound of a spectrum.
    fn back(&self, bins: &[(f32, f32); BINS]) -> [f32; SIZE] {
        let mut x = std::array::from_fn(|k| match bins.get(k) {
            // Backwards is forwards with every turn the other way.
            Some((re, im)) => (*re, -im),
            None => bins[SIZE - k],
        });
        self.turn(&mut x);
        x.map(|(re, _)| re / SIZE as f32)
    }

    fn turn(&self, x: &mut [(f32, f32); SIZE]) {
        for i in 0..SIZE {
            let at = ((i as u32).reverse_bits() >> (32 - SIZE.ilog2())) as usize;
            if i < at {
                x.swap(i, at);
            }
        }
        let mut half = 1;
        while half < SIZE {
            for start in (0..SIZE).step_by(half * 2) {
                for i in 0..half {
                    let (cos, sin) = self.turns[i * (SIZE / 2 / half)];
                    let (a, b) = (x[start + i], x[start + i + half]);
                    let b = (b.0 * cos - b.1 * sin, b.0 * sin + b.1 * cos);
                    x[start + i] = (a.0 + b.0, a.1 + b.1);
                    x[start + i + half] = (a.0 - b.0, a.1 - b.1);
                }
            }
            half *= 2;
        }
    }

    fn bands(&self, bins: &[f32; BINS]) -> Bands {
        let mut bands = [0.0; BANDS];
        for (band, power) in self.band_of.iter().zip(bins) {
            bands[*band] += power;
        }
        bands
    }
}

/// Seconds, the last one longer.
fn windows(stretch: Range<usize>) -> impl Iterator<Item = Range<usize>> {
    let count = (stretch.len() / WINDOW).max(1);
    (0..count).map(move |i| {
        let start = stretch.start + i * WINDOW;
        let end = if i + 1 == count {
            stretch.end
        } else {
            start + WINDOW
        };
        start..end
    })
}

/// As a logarithm.
fn loudness(sound: &[f32]) -> Vec<f32> {
    let power = |step: &[f32]| step.iter().map(|x| x * x).sum::<f32>() / STEP as f32;
    let steps = sound.as_chunks::<STEP>().0.iter();
    steps.map(|s| (power(s).sqrt() + SILENCE).ln()).collect()
}

/// The correlation, -1 to 1; 0 when one of them does not change.
fn alike(a: &[f32], b: &[f32]) -> f32 {
    let mean = |x: &[f32]| x.iter().sum::<f32>() / x.len() as f32;
    let (mean_a, mean_b) = (mean(a), mean(b));
    let (mut both, mut of_a, mut of_b) = (0.0, 0.0, 0.0);
    for (a, b) in a.iter().zip(b) {
        let (a, b) = (a - mean_a, b - mean_b);
        both += a * b;
        of_a += a * a;
        of_b += b * b;
    }
    let changes = |of: f32| of > 1e-6 * a.len() as f32;
    if changes(of_a) && changes(of_b) {
        both / (of_a * of_b).sqrt()
    } else {
        0.0
    }
}

fn median(x: &[f32]) -> f32 {
    let mut x = x.to_vec();
    let middle = x.len() / 2;
    *x.select_nth_unstable_by(middle, f32::total_cmp).1
}

#[cfg(all(test, target_os = "macos"))]
#[path = "../tests/talk/voices.rs"]
mod voices;

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: usize = RATE as usize;

    /// Noise that gets louder and quieter like syllables, another for every seed.
    fn voice(seconds: usize, seed: u32) -> Vec<f32> {
        let mut state = seed;
        let mut random = move || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 16) as f32 / 65_536.0
        };
        let mut volume = 0.0;
        (0..seconds * SECOND)
            .map(|i| {
                if i % (SECOND / 10) == 0 {
                    volume = 0.05 + 0.95 * random();
                }
                (random() - 0.5) * 0.3 * volume
            })
            .collect()
    }

    #[test]
    fn the_echo_is_silenced_and_my_voice_stays() {
        let theirs = voice(10, 1);
        let mut mine = vec![0.0; theirs.len()];
        let late = SECOND * 3 / 100;
        // 1 to 5 s: their sound, 30 ms late and a little quieter; 6 to 10 s: me.
        for i in SECOND..5 * SECOND {
            mine[i + late] = 0.9 * theirs[i];
        }
        let own = voice(4, 2);
        mine[6 * SECOND..].copy_from_slice(&own);
        mute_echo(
            &mut mine,
            &theirs,
            &[SECOND..5 * SECOND, 6 * SECOND..9 * SECOND],
        );
        assert!(mine[..6 * SECOND].iter().all(|s| *s == 0.0));
        assert!(mine[6 * SECOND..] == own);
    }

    #[test]
    fn i_am_heard_over_them() {
        let theirs = voice(4, 3);
        let over = voice(4, 4);
        let mine: Vec<f32> = theirs
            .iter()
            .zip(&over)
            .map(|(t, o)| 0.3 * t + 3.0 * o)
            .collect();
        let mut left = mine.clone();
        mute_echo(&mut left, &theirs, std::slice::from_ref(&(0..3 * SECOND)));
        assert!(left == mine);
    }

    #[test]
    fn a_word_of_mine_in_their_long_speech_stays() {
        let theirs = voice(20, 5);
        let mut mine: Vec<f32> = theirs.iter().map(|t| 0.3 * t).collect();
        let word = voice(1, 6);
        for (i, w) in word.iter().enumerate() {
            mine[10 * SECOND + i] += w;
        }
        let before = mine.clone();
        mute_echo(&mut mine, &theirs, std::slice::from_ref(&(0..19 * SECOND)));
        let word = 10 * SECOND..11 * SECOND;
        // It is there still, and without most of the echo.
        let power = |x: &[f32]| x.iter().map(|s| s * s).sum::<f32>();
        let kept = power(&mine[word.clone()]) / power(&before[word]);
        assert!((0.6..=1.0).contains(&kept), "{kept}");
        // Close to the word the echo stays, and hardly anywhere else.
        let far = mine[..9 * SECOND]
            .iter()
            .chain(&mine[12 * SECOND..19 * SECOND]);
        let left = far.filter(|s| **s != 0.0).count();
        assert!(left < SECOND, "{left}");
    }

    #[test]
    fn my_voice_over_theirs_is_hardly_ever_taken_for_an_echo() {
        let mut taken = 0;
        for seed in 0..50 {
            let theirs = voice(5, seed);
            let own = voice(5, seed + 100);
            let mut mine: Vec<f32> = theirs.iter().zip(&own).map(|(t, o)| 0.3 * t + o).collect();
            let before = mine.clone();
            mute_echo(&mut mine, &theirs, std::slice::from_ref(&(0..4 * SECOND)));
            taken += mine.iter().zip(&before).filter(|(m, b)| m != b).count();
        }
        // Of 200 s.
        assert!(taken <= 4 * SECOND, "{taken}");
    }

    #[test]
    fn even_sounds_are_not_alike() {
        // What is left of them is the rounding.
        for (a, b) in [(0.1, 0.3), (0.013, 0.7), (-3.3, -2.1)] {
            assert_eq!(alike(&[a; 300], &[b; 300]), 0.0);
        }
    }

    #[test]
    fn short_and_silent_sounds_are_left_alone() {
        for (mine, theirs) in [(0, 0), (0, SECOND), (SECOND, 0), (100, SECOND)] {
            let mut mine = vec![0.1; mine];
            let before = mine.clone();
            mute_echo(
                &mut mine,
                &vec![0.0; theirs],
                std::slice::from_ref(&(0..theirs)),
            );
            assert!(mine == before);
        }
    }

    /// Short answers over a long speech from the loudspeakers.
    #[cfg(target_os = "macos")]
    struct Over {
        them: &'static [(&'static str, &'static str)],
        me: &'static [(&'static str, &'static str)],
        /// How late the echo comes, in seconds.
        late: &'static [f64],
    }

    #[cfg(target_os = "macos")]
    #[derive(Default, Debug)]
    struct Found {
        words: usize,
        /// Half of the word or more is gone; any of it.
        lost: usize,
        touched: usize,
        /// Shares of the seconds of nothing but the echo.
        echo: usize,
        silenced: usize,
    }

    #[cfg(target_os = "macos")]
    impl Over {
        fn made(&self, loud: f32, echo: f32) -> Found {
            let even = |mut sound: Vec<f32>| {
                let power = sound.iter().map(|s| s * s).sum::<f32>() / sound.len() as f32;
                sound.iter_mut().for_each(|s| *s *= 0.08 / power.sqrt());
                sound
            };
            let get = |all: &'static [(&str, &str)]| -> Vec<Vec<f32>> {
                std::thread::scope(|s| {
                    let said: Vec<_> = all
                        .iter()
                        .map(|(voice, text)| s.spawn(move || super::voices::spoken(voice, text)))
                        .collect();
                    said.into_iter().map(|t| even(t.join().unwrap())).collect()
                })
            };
            let (them, me) = (get(self.them), get(self.me));
            let mut found = Found::default();
            let mut noise = voice(60, 77).into_iter().cycle();
            for (n, late) in self.late.iter().enumerate() {
                for (m, theirs) in them.iter().enumerate() {
                    let mut mine: Vec<f32> = theirs
                        .iter()
                        .map(|_| noise.next().unwrap() * 0.01)
                        .collect();
                    for (after, share) in [(0.0, 1.0), (0.021, 0.4), (0.063, 0.25), (0.14, 0.12)] {
                        let by = ((late + after) * SECOND as f64) as usize;
                        for i in by..mine.len() {
                            mine[i] += echo * share * theirs[i - by];
                        }
                    }
                    let mut words = Vec::new();
                    let mut at = SECOND + (n * 7_919 + m * 5_003) % SECOND;
                    let mut which = n * them.len() + m;
                    while at + 2 * SECOND < theirs.len() {
                        let word = &me[which % me.len()];
                        for (i, s) in word.iter().enumerate() {
                            mine[at + i] += loud * s;
                        }
                        words.push((at, word));
                        at += 3 * SECOND + (which * 3_001) % SECOND;
                        which += 1;
                    }
                    let whole = 0..theirs.len() - SECOND * 7 / 10;
                    mute_echo(&mut mine, theirs, std::slice::from_ref(&whole));
                    let zero = |step: &[f32]| step.iter().all(|s| *s == 0.0);
                    for (at, word) in &words {
                        // The steps of 50 ms with sound in them.
                        let steps: Vec<_> = (0..word.len() / 800)
                            .map(|i| i * 800..(i + 1) * 800)
                            .filter(|r| {
                                word[r.clone()].iter().map(|s| s * s).sum::<f32>() / 800.0
                                    > 0.02 * 0.02
                            })
                            .collect();
                        // Silenced, or left with less than half of its loudness.
                        let power = |step: &[f32]| step.iter().map(|s| s * s).sum::<f32>();
                        let gone = steps
                            .iter()
                            .filter(|r| {
                                let left = power(&mine[at + r.start..at + r.end]);
                                left < 0.25 * loud * loud * power(&word[(*r).clone()])
                            })
                            .count();
                        found.words += 1;
                        found.lost += usize::from(gone * 2 >= steps.len());
                        found.touched += usize::from(gone > 0);
                    }
                    let echo_from = (late * SECOND as f64) as usize;
                    for step in (echo_from..whole.end).step_by(800) {
                        if words.iter().all(|(at, word)| {
                            step + 800 <= at - 3_200 || step >= at + word.len() + 3_200
                        }) {
                            found.echo += 1;
                            found.silenced += usize::from(zero(&mine[step..step + 800]));
                        }
                    }
                }
            }
            found
        }
    }

    #[cfg(target_os = "macos")]
    const CHOSEN: Over = Over {
        them: &[
            (
                "Milena",
                "Мы посмотрели отчёт за прошлый месяц и увидели, что расходы на рекламу выросли почти вдвое, хотя новых покупателей стало ненамного больше. Поэтому предлагаю остановить две кампании, а деньги отдать тем, кто отвечает на письма.",
            ),
            (
                "Samantha",
                "The new version of the site is almost ready, but the payment page still fails on older phones. We have to test it again on Monday, and then show everything to the client before the end of the week, otherwise they will wait until spring.",
            ),
        ],
        me: &[
            ("Milena", "да"),
            ("Lesya", "так"),
            ("Samantha", "yes"),
            ("Eddy (Англійська (США))", "no"),
            ("Reed (Англійська (США))", "okay"),
            ("Flo (Англійська (США))", "well"),
            ("Milena", "понятно"),
        ],
        late: &[0.1, 0.17, 0.25, 0.35],
    };

    /// Not looked at before the thresholds were chosen: other words, delays and voices, but that the system has one Russian
    /// and one Ukrainian.
    #[cfg(target_os = "macos")]
    const CHECKED: Over = Over {
        them: &[
            (
                "Lesya",
                "У січні ми відкриваємо новий магазин біля вокзалу, тому шукаємо двох продавців і водія. Оголошення вже висить на сайті, та поки що прийшло лише три листи, і жоден нам не підійшов. Можливо, варто підняти зарплату.",
            ),
            (
                "Moira",
                "The winter catalogue goes to the printer on Thursday, so every photo has to be ready tomorrow evening. Two of them are still too dark, and the shoes on page seven have the wrong price. Could somebody check it once more tonight.",
            ),
            (
                "Rishi",
                "We moved all the orders to the new warehouse, and the drivers say it saves them almost an hour each day. What worries me is the roof, because water came in twice during the storm and spoiled eleven boxes of paper.",
            ),
        ],
        me: &[
            ("Milena", "конечно"),
            ("Karen", "right"),
            ("Lesya", "добре"),
            ("Fred", "sure"),
            ("Milena", "нет"),
            ("Junior", "yeah"),
            ("Ralph", "maybe"),
            ("Lesya", "ні"),
            ("Grandma (Англійська (США))", "fine"),
            ("Milena", "ага"),
            ("Daniel (Англійська (Велика Британія))", "agreed"),
            ("Kathy", "good"),
            ("Shelley (Англійська (США))", "of course"),
        ],
        late: &[0.12, 0.22, 0.28, 0.38],
    };

    /// cargo test -p tyts-calls --lib short_answers -- --ignored --nocapture
    #[test]
    #[ignore = "needs the voices of a Mac, a minute"]
    #[cfg(target_os = "macos")]
    fn short_answers_over_the_echo_stay() {
        type Most = fn(usize) -> usize;
        // Quieter than an echo of 0.3, and in a louder one: only to know.
        let rows: [(f32, f32, Most); 5] = [
            (1.0, 0.3, |_| 1),
            (0.3, 0.3, |words| words / 10),
            (0.1, 0.3, |words| words),
            (1.0, 0.6, |words| words),
            (0.3, 0.6, |words| words),
        ];
        for (name, voices) in [("chosen on", CHOSEN), ("checked on", CHECKED)] {
            for (loud, echo, most) in rows {
                let found = voices.made(loud, echo);
                println!("{name}, me {loud}, echo {echo}: {found:?}");
                assert!(found.lost <= most(found.words));
            }
        }
    }
}
