use crate::dism::NamedState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Capability(&'static str),
    Feature(&'static str),
}

#[derive(Debug, Clone, Copy)]
pub struct Component {
    pub id: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub parts: &'static [Part],
}

use Part::{Capability as C, Feature as F};

pub const CATALOG: &[Component] = &[
    Component {
        id: "internet-explorer",
        title: "Internet Explorer and IE mode",
        description: "The Internet Explorer engine. Edge's IE mode stops working.",
        parts: &[C("Browser.InternetExplorer"), F("Internet-Explorer-Optional-amd64")],
    },
    Component {
        id: "media-player-legacy",
        title: "Windows Media Player Legacy",
        description: "The old Windows Media Player (wmplayer.exe). The modern Media Player app is not affected.",
        parts: &[C("Media.WindowsMediaPlayer"), F("WindowsMediaPlayer")],
    },
    Component {
        id: "wordpad",
        title: "WordPad",
        description: "The WordPad editor (only on builds that still include it).",
        parts: &[C("Microsoft.Windows.WordPad")],
    },
    Component {
        id: "paint-legacy",
        title: "Paint (Windows 10 classic)",
        description: "The classic Paint shipped as a Windows 10 component. The Paint app from the Store is not affected.",
        parts: &[C("Microsoft.Windows.MSPaint")],
    },
    Component {
        id: "steps-recorder",
        title: "Steps Recorder",
        description: "The Steps Recorder screen-recording tool (psr.exe).",
        parts: &[C("App.StepsRecorder")],
    },
    Component {
        id: "math-input",
        title: "Math Input Panel",
        description: "Handwritten math recognition (Math Input Panel).",
        parts: &[C("MathRecognizer")],
    },
    Component {
        id: "quick-assist-legacy",
        title: "Quick Assist (Windows 10 classic)",
        description: "The classic Quick Assist remote-help component. The Quick Assist app from the Store is not affected.",
        parts: &[C("App.Support.QuickAssist")],
    },
    Component {
        id: "powershell-ise",
        title: "Windows PowerShell ISE",
        description: "The PowerShell script editor. PowerShell itself stays.",
        parts: &[C("Microsoft.Windows.PowerShell.ISE")],
    },
    Component {
        id: "openssh-client",
        title: "OpenSSH Client",
        description: "The ssh and scp command-line tools.",
        parts: &[C("OpenSSH.Client")],
    },
    Component {
        id: "fax-scan",
        title: "Windows Fax and Scan",
        description: "The Fax and Scan program. Printing and other scanning apps are not affected.",
        parts: &[C("Print.Fax.Scan")],
    },
    Component {
        id: "print-management",
        title: "Print Management console",
        description: "The Print Management administration console. Printing itself is not affected.",
        parts: &[C("Print.Management.Console")],
    },
    Component {
        id: "hello-face",
        title: "Windows Hello Face",
        description: "Face sign-in. Windows Hello PIN and fingerprint keep working.",
        parts: &[C("Hello.Face")],
    },
    Component {
        id: "handwriting",
        title: "Handwriting recognition",
        description: "Pen handwriting recognition for the installed languages.",
        parts: &[C("Language.Handwriting")],
    },
    Component {
        id: "speech",
        title: "Speech recognition",
        description: "Voice recognition for the installed languages. Narrator voices (text to speech) stay.",
        parts: &[C("Language.Speech")],
    },
    Component {
        id: "extra-wallpapers",
        title: "Extra wallpapers",
        description: "The additional built-in wallpaper collection.",
        parts: &[C("Microsoft.Wallpapers.Extended")],
    },
    Component {
        id: "work-folders",
        title: "Work Folders client",
        description: "Sync with a company Work Folders server.",
        parts: &[F("WorkFolders-Client")],
    },
    Component {
        id: "recall",
        title: "Recall",
        description: "The Recall snapshot feature (only on builds that include it).",
        parts: &[F("Recall")],
    },
];

pub fn find(id: &str) -> Option<&'static Component> {
    CATALOG.iter().find(|c| c.id.eq_ignore_ascii_case(id))
}

pub fn unknown_ids(ids: &[String]) -> Vec<String> {
    ids.iter().filter(|i| find(i).is_none()).cloned().collect()
}

fn capability_matches(prefix: &str, name: &str) -> bool {
    let head = name.split('~').next().unwrap_or(name);
    head.eq_ignore_ascii_case(prefix)
        || (head.len() > prefix.len()
            && head[..prefix.len()].eq_ignore_ascii_case(prefix)
            && head.as_bytes()[prefix.len()] == b'.')
}

fn capability_present(state: &str) -> bool {
    let s = state.to_ascii_lowercase();
    s == "installed" || s == "install pending"
}

fn feature_present(state: &str) -> bool {
    let s = state.to_ascii_lowercase();
    !(s.contains("payload removed") || s == "disable pending" || s.is_empty())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Capability(String),
    Feature(String),
}

pub fn is_only_turned_off(target: &Target, list: &[NamedState]) -> bool {
    match target {
        Target::Capability(_) => false,
        Target::Feature(n) => list.iter().any(|f| f.name.eq_ignore_ascii_case(n) && f.state.eq_ignore_ascii_case("disabled")),
    }
}

pub fn is_present(target: &Target, list: &[NamedState]) -> bool {
    match target {
        Target::Capability(n) => list.iter().any(|c| c.name.eq_ignore_ascii_case(n) && capability_present(&c.state)),
        Target::Feature(n) => list.iter().any(|f| f.name.eq_ignore_ascii_case(n) && feature_present(&f.state)),
    }
}

pub fn targets(component: &Component, capabilities: &[NamedState], features: &[NamedState]) -> Vec<Target> {
    let mut out = Vec::new();
    for part in component.parts {
        match part {
            Part::Capability(prefix) => {
                for c in capabilities {
                    if capability_matches(prefix, &c.name) && capability_present(&c.state) {
                        out.push(Target::Capability(c.name.clone()));
                    }
                }
            }
            Part::Feature(name) => {
                if let Some(f) = features.iter().find(|f| f.name.eq_ignore_ascii_case(name)) {
                    if feature_present(&f.state) {
                        out.push(Target::Feature(f.name.clone()));
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ns(name: &str, state: &str) -> NamedState {
        NamedState { name: name.into(), state: state.into() }
    }

    #[test]
    fn ids_are_unique_and_lowercase() {
        let mut seen = std::collections::HashSet::new();
        for c in CATALOG {
            assert!(seen.insert(c.id), "duplicate id {}", c.id);
            assert_eq!(c.id, c.id.to_ascii_lowercase());
            assert!(!c.parts.is_empty());
        }
    }

    #[test]
    fn protected_names_are_not_in_the_catalog() {
        let protected_caps = [
            "Language.Basic~~~en-US~0.0.1.0",
            "Language.OCR~~~en-US~0.0.1.0",
            "Language.TextToSpeech~~~en-US~0.0.1.0",
            "Microsoft.Windows.Ethernet.Client.Realtek.Rtcx21~~~~0.0.1.0",
            "Microsoft.Windows.Wifi.Client.Intel.Netwtw14~~~~0.0.1.0",
            "Microsoft.Windows.Notepad.System~~~~0.0.1.0",
            "DirectX.Configuration.Database~~~~0.0.1.0",
            "VBSCRIPT~~~~",
            "WMIC~~~~",
            "Windows.Client.ShellComponents~~~~0.0.1.0",
            "OneCoreUAP.OneSync~~~~0.0.1.0",
            "Microsoft.Windows.Notepad~~~~0.0.1.0",
            "Windows.Kernel.LA57~~~~0.0.1.0",
            "Microsoft.Windows.Ethernet.Client.Vmware.Vmxnet3~~~~0.0.1.0",
            "Microsoft.Windows.Sense.Client~~~~",
        ];
        let caps: Vec<NamedState> = protected_caps.iter().map(|n| ns(n, "Installed")).collect();
        let protected_features = [
            "Printing-PrintToPDFServices-Features",
            "Printing-XPSServices-Features",
            "Printing-Foundation-Features",
            "SearchEngine-Client-Package",
            "Microsoft-Hyper-V-All",
            "VirtualMachinePlatform",
            "HypervisorPlatform",
            "Microsoft-Windows-Subsystem-Linux",
            "NetFx4-AdvSrvs",
            "MediaPlayback",
            "Windows-Defender-Default-Definitions",
            "DirectPlay",
            "SMB1Protocol",
            "MicrosoftWindowsPowerShellV2Root",
            "Microsoft-RemoteDesktopConnection",
        ];
        let feats: Vec<NamedState> = protected_features.iter().map(|n| ns(n, "Enabled")).collect();
        for c in CATALOG {
            assert!(targets(c, &caps, &feats).is_empty(), "{} matches a protected component", c.id);
        }
    }

    #[test]
    fn capability_prefix_matching() {
        assert!(capability_matches("Hello.Face", "Hello.Face.20134~~~~0.0.1.0"));
        assert!(capability_matches("Language.Speech", "Language.Speech~~~en-US~0.0.1.0"));
        assert!(capability_matches("OpenSSH.Client", "OpenSSH.Client~~~~0.0.1.0"));
        assert!(!capability_matches("OpenSSH.Client", "OpenSSH.ClientX~~~~0.0.1.0"));
        assert!(!capability_matches("Media.WindowsMediaPlayer", "Media.WindowsMediaPlayerX~~~~0.0.12.0"));
        assert!(!capability_matches("Language.Speech", "Language.SpeechX~~~en-US~0.0.1.0"));
    }

    #[test]
    fn targets_only_present_items() {
        let caps = vec![
            ns("Browser.InternetExplorer~~~~0.0.11.0", "Not Present"),
            ns("Media.WindowsMediaPlayer~~~~0.0.12.0", "Installed"),
            ns("Language.Speech~~~en-US~0.0.1.0", "Installed"),
            ns("Language.Speech~~~de-DE~0.0.1.0", "Installed"),
        ];
        let feats = vec![
            ns("WindowsMediaPlayer", "Enabled"),
            ns("Internet-Explorer-Optional-amd64", "Disabled with Payload Removed"),
            ns("WorkFolders-Client", "Disabled"),
        ];
        assert!(targets(find("internet-explorer").unwrap(), &caps, &feats).is_empty());
        assert_eq!(
            targets(find("media-player-legacy").unwrap(), &caps, &feats),
            vec![
                Target::Capability("Media.WindowsMediaPlayer~~~~0.0.12.0".into()),
                Target::Feature("WindowsMediaPlayer".into())
            ]
        );
        assert_eq!(targets(find("speech").unwrap(), &caps, &feats).len(), 2);
        assert_eq!(targets(find("work-folders").unwrap(), &caps, &feats), vec![Target::Feature("WorkFolders-Client".into())]);
    }

    #[test]
    fn presence_after_removal() {
        let t = Target::Feature("WindowsMediaPlayer".into());
        assert!(is_present(&t, &[ns("WindowsMediaPlayer", "Enabled")]));
        assert!(!is_present(&t, &[ns("WindowsMediaPlayer", "Disabled with Payload Removed")]));
        let wf = Target::Feature("WorkFolders-Client".into());
        assert!(is_only_turned_off(&wf, &[ns("WorkFolders-Client", "Disabled")]));
        assert!(!is_only_turned_off(&wf, &[ns("WorkFolders-Client", "Enabled")]));
        assert!(!is_only_turned_off(&Target::Capability("X".into()), &[ns("X", "Disabled")]));
        assert!(!is_present(&t, &[]));
        let c = Target::Capability("Media.WindowsMediaPlayer~~~~0.0.12.0".into());
        assert!(!is_present(&c, &[ns("Media.WindowsMediaPlayer~~~~0.0.12.0", "Not Present")]));
    }

    #[test]
    fn unknown() {
        assert_eq!(unknown_ids(&["recall".into(), "nope".into()]), vec!["nope".to_string()]);
    }
}
