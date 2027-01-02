//! Durable Ateed studio job so fetch/train/datagen can be restarted after a crash.

use mujrim_study::durable;

use super::ateed_studio::AteedCliCommand;
use super::settings::AppSettings;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ActiveAteedJob {
    pub command: AteedCliCommand,
    pub summary: String,
}

impl ActiveAteedJob {
    pub fn path() -> std::path::PathBuf {
        let mut path = AppSettings::config_path();
        path.set_file_name("active-ateed-job.toml");
        path
    }

    pub fn load() -> Option<Self> {
        let contents = durable::read_text(&Self::path())?;
        toml::from_str(&contents).ok()
    }

    pub fn save(&self) {
        if let Ok(encoded) = toml::to_string_pretty(self) {
            let _ = durable::atomic_write_text(&Self::path(), &encoded);
        }
    }

    pub fn clear() {
        durable::remove_file(&Self::path());
    }

    pub fn from_command(command: AteedCliCommand) -> Self {
        let summary = match &command {
            AteedCliCommand::Fetch { url, output, .. } => {
                format!("The download of {url} into {output} did not finish.")
            }
            AteedCliCommand::Datagen {
                games,
                positions,
                output,
                ..
            } => {
                let amount = positions.unwrap_or(*games);
                format!("Self-play for {amount} positions into {output} did not finish.")
            }
            AteedCliCommand::Decode { input, output, .. } => {
                format!("Converting {input} into {output} did not finish.")
            }
            AteedCliCommand::Merge { data, output, .. } => {
                format!("Mixing {data} into {output} did not finish.")
            }
        };
        Self { command, summary }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unfinished_job_is_offered_again_but_not_one_of_the_old_trainer() {
        let command = AteedCliCommand::Datagen {
            games: 8,
            positions: None,
            depth: 6,
            output: "data.txt".to_owned(),
            format: "text".to_owned(),
        };
        let job = ActiveAteedJob::from_command(command);
        assert!(job.summary.contains("8 positions into data.txt"));
        let saved = toml::to_string_pretty(&job).unwrap();
        assert_eq!(toml::from_str::<ActiveAteedJob>(&saved).unwrap(), job);
        let old = "summary = 'x'\n[command.Train]\ndata = 'data.txt'\nepochs = 8\n";
        assert!(toml::from_str::<ActiveAteedJob>(old).is_err());
    }
}
