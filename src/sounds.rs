use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use uuid::Uuid;

pub fn upload_sound(
    id: &str,
    file_path_str: &str,
    target_dir: &Path,
    save_rate: u64,
    save_channels: u32,
) -> Result<(), String> {
    let file_path = PathBuf::from(file_path_str);
    let file_exist = file_path.try_exists().unwrap_or(false);

    if !file_exist {
        return Err("File doesn't exist".to_string());
    }

    let target_path = target_dir.join(format!("{id}.wav"));

    Command::new("ffmpeg")
        .args([
            "-loglevel",
            "quiet",
            "-i",
            &file_path_str,
            "-ar",
            &save_rate.to_string(),
            "-ac",
            &save_channels.to_string(),
            "-c:a",
            "pcm_f32le",
            target_path.to_str().unwrap(),
        ])
        .output()
        .map_err(|err: std::io::Error| format!("Failed to call ffmpeg: {}", err))?;

    Ok(())
}

pub fn sound_path(sounds_dir: &Path, id: &Uuid) -> PathBuf {
    sounds_dir.join(format!("{id}.wav"))
}

pub fn delete_sound_file(sounds_dir: &Path, id: &Uuid) -> Result<(), String> {
    let path = sound_path(sounds_dir, id);

    if !path.try_exists().unwrap_or(false) {
        return Err("Sound file doesn't exist".to_string());
    }

    fs::remove_file(&path).map_err(|err| format!("Failed to delete sound file: {err}"))?;

    Ok(())
}
