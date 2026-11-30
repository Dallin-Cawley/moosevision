//! Settings. Every option can be given as a command-line flag or an environment
//! variable (`MOOSEVISION_*`), which is how the Docker image is configured.
//! Defaults match the Python tool's `configs/default.yaml`, so both share label caches.

use std::path::PathBuf;

use clap::{ArgAction, Args, builder::BoolishValueParser};

pub const DEFAULT_DISTRACTORS: &str = "coyote,fox,black bear,bobcat,rabbit,squirrel,raccoon,bird,turkey,cow,horse";

/// Which inference engine and GPU to use.
#[derive(Args, Debug, Clone)]
pub struct EngineArgs {
    /// Folder with the exported models (manifest.json, *.onnx, text-embeddings.json).
    #[arg(long, env = "MOOSEVISION_MODELS", default_value = "models")]
    pub models: PathBuf,

    /// Engines to try, in order; ones not built into this binary or not working are skipped.
    #[arg(long, env = "MOOSEVISION_PROVIDERS", value_delimiter = ',', default_value = "cuda,migraphx,directml,openvino,cpu")]
    pub providers: Vec<String>,

    /// GPU to use: `auto` (the card with the most video memory), a number, or part of its name.
    /// OpenVINO: `auto` (the GPU), `npu`, a number, or an OpenVINO device such as `GPU.1`.
    #[arg(long, env = "MOOSEVISION_GPU", default_value = "auto")]
    pub gpu: String,

    /// OpenVINO keeps the models it compiled for the GPU here, so later starts are quicker.
    #[arg(long, env = "MOOSEVISION_OPENVINO_CACHE")]
    pub openvino_cache: Option<PathBuf>,

    /// OpenVINO's number precision on the GPU: FP32 (the same results as the CPU) or FP16 (faster;
    /// a close call between two species can come out the other way).
    #[arg(long, env = "MOOSEVISION_OPENVINO_PRECISION", default_value = "FP32", value_parser = ["FP32", "FP16", "ACCURACY"])]
    pub openvino_precision: String,
}

/// How model output becomes labels. Changing these never re-runs a model.
#[derive(Args, Debug, Clone)]
pub struct LabelArgs {
    /// MegaDetector boxes below this confidence are not stored.
    #[arg(long, env = "MOOSEVISION_DETECTION_THRESHOLD", default_value_t = 0.2)]
    pub detection_threshold: f64,
    /// Box confidence that counts as "an animal/person is there".
    #[arg(long, env = "MOOSEVISION_ANIMAL_THRESHOLD", default_value_t = 0.4)]
    pub animal_threshold: f64,
    /// Person-box confidence that names a human (a weaker person box above animal_threshold
    /// still counts as an animal, and smoothing can confirm the human from a neighbouring frame).
    #[arg(long, env = "MOOSEVISION_HUMAN_THRESHOLD", default_value_t = 0.6)]
    pub human_threshold: f64,
    /// Species probability needed to name deer/elk/cougar/turkey/wild_canid (moose: being the top species is enough).
    #[arg(long, env = "MOOSEVISION_OTHER_MIN_CONFIDENCE", default_value_t = 0.5)]
    pub other_min_confidence: f64,
    /// Below this an animal is ruled out; between this and the threshold it is "unsettled".
    #[arg(long, env = "MOOSEVISION_UNSETTLED_MIN", default_value_t = 0.2)]
    pub unsettled_min: f64,
    /// p(dog) a canid needs to be labelled a (domestic) dog; below it, any canid is `wild_canid`.
    #[arg(long, env = "MOOSEVISION_DOG_MIN_CONFIDENCE", default_value_t = 0.9)]
    pub dog_min_confidence: f64,
    /// p(moose) needed for smoothing to rescue a moose that isn't the top species.
    #[arg(long, env = "MOOSEVISION_SMOOTH_MIN_MOOSE", default_value_t = 0.1)]
    pub smooth_min_moose: f64,
    /// Boxes whose shorter side is below this fraction of the image count as an animal but name nothing.
    #[arg(long, env = "MOOSEVISION_MIN_BOX_SIDE", default_value_t = 0.06)]
    pub min_box_side: f64,
    /// Height of the camera's info bar at the bottom of each photo, as a fraction of the height.
    #[arg(long, env = "MOOSEVISION_INFO_BAR_FRACTION", default_value_t = 0.06)]
    pub info_bar_fraction: f64,
    /// Context padding around each animal box before classifying its species.
    #[arg(long, env = "MOOSEVISION_CROP_PAD", default_value_t = 0.15)]
    pub crop_pad: f64,
    /// Crops larger than this (pixels) are shrunk first.
    #[arg(long, env = "MOOSEVISION_CROP_MAX_SIDE", default_value_t = 518)]
    pub crop_max_side: u32,
    /// More species the classifier may pick: turkey is a label, coyote/fox are wild_canid, a box won by any other names nothing.
    #[arg(long, env = "MOOSEVISION_DISTRACTORS", value_delimiter = ',', default_value = DEFAULT_DISTRACTORS)]
    pub distractors: Vec<String>,
    /// Species that can't occur at these cameras (e.g. `cow,horse,black bear`): they can't be a box's
    /// top species. Unlike `distractors`, changing this re-uses stored labels.
    #[arg(long, env = "MOOSEVISION_IGNORE_SPECIES", value_delimiter = ',', default_value = "")]
    pub ignore_species: Vec<String>,
    /// An unidentified animal photo taken at most this many seconds after a moose photo is
    /// labelled moose too (0 = off).
    #[arg(long, env = "MOOSEVISION_CARRY_MOOSE_SECS", default_value_t = 10.0)]
    pub carry_moose_secs: f64,
    /// In an event with at least this many moose photos and no other animal species, an
    /// unidentified animal photo is labelled moose too (0 = off).
    #[arg(long, env = "MOOSEVISION_EVENT_MOOSE_MIN", default_value_t = 3)]
    pub event_moose_min: usize,
}

#[derive(Args, Debug, Clone)]
pub struct SortArgs {
    /// Photo folders or files. In the environment, separate several with `;`.
    /// (`serve` doesn't need them: the app opens workspaces of its own.)
    #[arg(env = "MOOSEVISION_INPUT", value_delimiter = ';')]
    pub inputs: Vec<PathBuf>,

    /// Output folder.
    #[arg(short, long, env = "MOOSEVISION_OUTPUT", default_value = "sorted")]
    pub out: PathBuf,

    /// Label store (default: <out>/labels.jsonl).
    #[arg(long, env = "MOOSEVISION_LABELS")]
    pub labels: Option<PathBuf>,

    /// Confirm an unsettled animal from a neighbouring frame (`--smooth=false` turns it off).
    #[arg(long, env = "MOOSEVISION_SMOOTH", default_value = "true", action = ArgAction::Set,
          value_parser = BoolishValueParser::new(), num_args = 0..=1, require_equals = true, default_missing_value = "true")]
    pub smooth: bool,

    /// Inputs span several camera sites: sort each into <out>/<Site N>/.
    #[arg(long, env = "MOOSEVISION_PER_SITE", default_value = "false", action = ArgAction::Set,
          value_parser = BoolishValueParser::new(), num_args = 0..=1, require_equals = true, default_missing_value = "true")]
    pub per_site: bool,

    /// Only fill the label store (labels.jsonl); make no folders.
    #[arg(long, env = "MOOSEVISION_LABELS_ONLY", default_value = "false", action = ArgAction::Set,
          value_parser = BoolishValueParser::new(), num_args = 0..=1, require_equals = true, default_missing_value = "true")]
    pub labels_only: bool,

    /// Label and print only; write nothing.
    #[arg(short = 'n', long, env = "MOOSEVISION_DRY_RUN", default_value = "false", action = ArgAction::Set,
          value_parser = BoolishValueParser::new(), num_args = 0..=1, require_equals = true, default_missing_value = "true")]
    pub dry_run: bool,

    /// How photos are placed in event folders: auto (symlink, else hardlink, else copy) | symlink | hardlink | copy.
    #[arg(long, env = "MOOSEVISION_LINK_MODE", default_value = "auto",
          value_parser = ["auto", "symlink", "hardlink", "copy"])]
    pub link_mode: String,

    /// Times are written exactly as the camera shows them (`none`). Give a zone (`MDT`, `-06:00`, …)
    /// only if every camera kept that one fixed offset all year: then written times carry it.
    #[arg(long, env = "MOOSEVISION_CAMERA_TZ", default_value = "none")]
    pub camera_tz: String,

    /// Threads reading and preparing photos (0 = number of CPU cores).
    #[arg(long, env = "MOOSEVISION_THREADS", default_value_t = 0)]
    pub threads: usize,

    /// After sorting, make the event folders real copies with each photo's labels as XMP keywords
    /// (originals are never changed). `--export` alone: in the output folder; `--export DIR`: into DIR
    /// (with `--per-site`, DIR/Site N).
    #[arg(long, env = "MOOSEVISION_EXPORT", num_args = 0..=1, default_missing_value = "", value_name = "DIR")]
    pub export: Option<String>, // "" = in place (clap's path parser rejects an empty value)

    /// With --export: also zip the exported folder. `--zip` alone: <folder>.zip next to it.
    #[arg(long, env = "MOOSEVISION_ZIP", num_args = 0..=1, default_missing_value = "", value_name = "PATH", requires = "export")]
    pub zip: Option<String>, // "" = <folder>.zip

    #[command(flatten)]
    pub engine: EngineArgs,

    #[command(flatten)]
    pub label: LabelArgs,
}

#[derive(Args, Debug, Clone)]
pub struct DoctorArgs {
    /// Time the detector on each GPU.
    #[arg(long, env = "MOOSEVISION_BENCHMARK", default_value = "true", action = ArgAction::Set,
          value_parser = BoolishValueParser::new(), num_args = 0..=1, require_equals = true, default_missing_value = "true")]
    pub benchmark: bool,

    #[command(flatten)]
    pub engine: EngineArgs,

    #[command(flatten)]
    pub label: LabelArgs,
}
