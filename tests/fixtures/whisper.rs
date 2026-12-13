//! Standalone test double for Faster Whisper XXL. No audio, model or GPU needed.
use std::{env, fs, path::PathBuf, process, thread, time::Duration};

fn main() {
    let mut args = env::args_os().skip(1);
    let audio = PathBuf::from(args.next().unwrap());
    let folder = PathBuf::from(args.skip_while(|s| s != "--output_dir").nth(1).unwrap());
    let output = folder
        .join(audio.file_name().unwrap())
        .with_extension("txt");
    match fs::read_to_string(&audio).unwrap().as_str() {
        "success" => fs::write(output, "finished transcript").unwrap(),
        "missing" => (),
        "failure" => {
            fs::write(output, "partial").unwrap();
            eprintln!("fixture transcription error");
            process::exit(2);
        }
        "cancel" => {
            fs::write(output, "partial").unwrap();
            fs::write(audio.with_extension("ready"), []).unwrap();
            thread::sleep(Duration::from_secs(15));
            process::exit(3);
        }
        "conflict" => {
            fs::write(output, "completed").unwrap();
            fs::write(audio.with_extension("txt"), "user edits").unwrap();
        }
        _ => panic!("unknown fixture"),
    }
}
