mod asset;
mod baseline;
mod bench;
mod compute;
mod graphics;
mod overlay;
mod readback;
mod scene;
mod window;

use scene::{Mode, Settings, COUNTS};
use std::path::{Path, PathBuf};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const ROOT: u32 = u32::MAX;
const ROOT_PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

fn failure(message: impl Into<String>) -> Box<dyn std::error::Error> {
    std::io::Error::other(message.into()).into()
}

struct Options {
    bench: bool,
    tree: PathBuf,
    source: PathBuf,
    bark: PathBuf,
    size: [u32; 2],
    settings: Settings,
    mode: Option<Mode>,
    count: Option<usize>,
    frames: usize,
    warmup: usize,
    detail: bool,
    capture: Option<PathBuf>,
    csv: Option<PathBuf>,
}

impl Options {
    fn parse() -> Result<Option<Self>> {
        let mut options = Self {
            bench: false,
            tree: Path::new(ROOT_PATH).join("docs/parametric-trees/hero-oak"),
            source: Path::new(ROOT_PATH).join("assets/models/hero_oak/igor/oak_lod0.glb"),
            bark: graphics::default_bark(),
            size: [1280, 720],
            settings: Settings::default(),
            mode: None,
            count: None,
            frames: 40,
            warmup: 12,
            detail: false,
            capture: None,
            csv: None,
        };
        let mut args = std::env::args().skip(1);
        while let Some(flag) = args.next() {
            let mut value = || {
                args.next()
                    .ok_or_else(|| failure(format!("missing value for {flag}")))
            };
            match flag.as_str() {
                "-h" | "--help" => {
                    println!(
                        "Colibri DNA tree rendering experiment
  --bench                   Run offscreen and print CSV (all modes by default)
  --mode proc4|dna-hw|dna-compute|all
                            Choose renderer (the window starts in DNA compute)
  --count N                 Select one of 1, 100, 1000, 7000, 10000
  --size WIDTHxHEIGHT       Default 1280x720
  --tree DIR                Directory with tree.bin and tree.uv.bin
  --source GLB              Original wood for the PROC4 reference
  --bark DIR                Directory with albedo.png and normal.png
  --frames N --warmup N     Benchmark frame counts (40 and 12)
  --capture DIR             Save the last benchmark frame of each run as PNG
  --csv FILE                Write benchmark data separately from PROC4 logs
  --detail                  Start close to the bark
  --shadows --no-lod --no-cull --no-textures
  --axis N --around N       Sampling limits (2..32 and 6..64)
  --budget N                Point cap preset index (1..5)"
                    );
                    return Ok(None);
                }
                "--bench" => options.bench = true,
                "--tree" => options.tree = value()?.into(),
                "--source" => options.source = value()?.into(),
                "--bark" => options.bark = value()?.into(),
                "--size" => {
                    let input = value()?;
                    let (w, h) = input
                        .split_once('x')
                        .ok_or_else(|| failure("expected WIDTHxHEIGHT"))?;
                    options.size = [w.parse()?, h.parse()?];
                }
                "--frames" => options.frames = value()?.parse()?,
                "--warmup" => options.warmup = value()?.parse()?,
                "--capture" => options.capture = Some(value()?.into()),
                "--csv" => options.csv = Some(value()?.into()),
                "--detail" => options.detail = true,
                "--shadows" => options.settings.shadows = true,
                "--no-lod" => options.settings.lod = false,
                "--no-cull" => options.settings.culling = false,
                "--no-textures" => options.settings.textures = false,
                "--axis" => options.settings.axis = value()?.parse()?,
                "--around" => options.settings.radial = value()?.parse()?,
                "--budget" => {
                    let index: usize = value()?.parse()?;
                    options.settings.budget = index
                        .checked_sub(1)
                        .ok_or_else(|| failure("budget preset starts at 1"))?;
                }
                "--count" => options.count = Some(value()?.parse()?),
                "--mode" => {
                    options.mode = match value()?.as_str() {
                        "dna" | "dna-hw" => Some(Mode::DnaHardware),
                        "dna-c" | "dna-compute" => Some(Mode::DnaCompute),
                        "proc4" => Some(Mode::Proc4),
                        "both" | "all" => None,
                        _ => {
                            return Err(failure(
                                "expected --mode proc4, dna-hw, dna-compute or all",
                            ))
                        }
                    }
                }
                _ => return Err(failure(format!("unknown option {flag}"))),
            }
        }
        if options.frames == 0
            || !options.size.iter().all(|n| (64..=8192).contains(n))
            || !(2..=32).contains(&options.settings.axis)
            || !(6..=64).contains(&options.settings.radial)
            || options.settings.budget >= scene::BUDGETS.len()
            || options.count.is_some_and(|n| !COUNTS.contains(&n))
        {
            return Err(failure("argument out of range; see --help"));
        }
        Ok(Some(options))
    }
}

fn run() -> Result<()> {
    let Some(options) = Options::parse()? else {
        return Ok(());
    };
    baseline::configure();
    let num_threads = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(12);
    bevy_tasks::ComputeTaskPool::get_or_init(|| {
        bevy_tasks::TaskPoolBuilder::new()
            .num_threads(num_threads)
            .build()
    });
    if options.bench {
        bench::run(options)
    } else {
        window::run(options)
    }
}

fn main() {
    if let Err(error) = run() {
        eprintln!("colibri-dna: {error}");
        std::process::exit(1);
    }
}
