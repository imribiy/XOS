use crate::request::{LocalAccount, SkipOobe};

#[derive(Debug, Clone)]
pub struct UnattendParams {
    pub architecture: String,
    pub pick_edition_index: Option<u32>,
    pub local_account: Option<LocalAccount>,
    pub bypass_hardware: bool,
    pub skip_oobe: Option<SkipOobe>,
    pub image_language: String,
    pub lab_auto_disk: bool,
    pub edition_id: String,
    pub computer_name: Option<String>,
    pub time_zone: Option<String>,
    pub owner: Option<String>,
    pub organization: Option<String>,
}

pub fn edition_id_from_name(name: &str) -> Option<&'static str> {
    let lower = name.trim().to_ascii_lowercase();
    let rest = lower.strip_prefix("windows ")?;
    let rest = rest.split_once(' ').map(|(_, r)| r).unwrap_or(rest);
    Some(match rest.trim() {
        "home" => "Core",
        "home n" => "CoreN",
        "home single language" => "CoreSingleLanguage",
        "pro" => "Professional",
        "pro n" => "ProfessionalN",
        "pro for workstations" => "ProfessionalWorkstation",
        "pro n for workstations" => "ProfessionalWorkstationN",
        "education" => "Education",
        "education n" => "EducationN",
        "pro education" => "ProfessionalEducation",
        "pro education n" => "ProfessionalEducationN",
        "enterprise" => "Enterprise",
        "enterprise n" => "EnterpriseN",
        "enterprise ltsc" | "enterprise ltsc 2021" | "enterprise ltsc 2024" => "EnterpriseS",
        "enterprise n ltsc" | "enterprise n ltsc 2021" | "enterprise n ltsc 2024" => "EnterpriseSN",
        "iot enterprise" => "IoTEnterprise",
        "iot enterprise ltsc" | "iot enterprise ltsc 2021" | "iot enterprise ltsc 2024" => "IoTEnterpriseS",
        "iot enterprise ltsc subscription" | "iot enterprise ltsc 2024 subscription" => "IoTEnterpriseSK",
        _ => return None,
    })
}

pub fn generic_key(edition_id: &str) -> Option<&'static str> {
    Some(match edition_id.trim().to_ascii_lowercase().as_str() {
        "core" => "YTMG3-N6DKC-DKB77-7M9GH-8HVX7",
        "coren" => "4CPRK-NM3K3-X6XXQ-RXX86-WXCHW",
        "coresinglelanguage" => "BT79Q-G7N6G-PGBYW-4YWX6-6F4BT",
        "professional" => "VK7JG-NPHTM-C97JM-9MPGT-3V66T",
        "professionaln" => "2B87N-8KFHP-DKV6R-Y2C8J-PKCKT",
        "professionalworkstation" => "DXG7C-N36C4-C4HTG-X4T3X-2YV77",
        "professionalworkstationn" => "WYPNQ-8C467-V2W6J-TX4WX-WT2RQ",
        "education" => "YNMGQ-8RYV3-4PGQ3-C8XTP-7CFBY",
        "educationn" => "84NGF-MHBT6-FXBX8-QWJK7-DRR8H",
        "professionaleducation" => "8PTT6-RNW4C-6V7J2-C2D3X-MHBPB",
        "professionaleducationn" => "YVWGF-BXNMC-HTQYQ-CPQ99-66QFC",
        "enterprise" => "XGVPP-NMH47-7TTHJ-W3FW7-8HV2C",
        "enterprisen" => "WGGHN-J84D6-QYCPR-T7PJ7-X766F",
        "enterprises" => "M7XTQ-FN8P6-TTKYV-9D4CC-J462D",
        "enterprisesn" => "92NFX-8DJQP-P6BBQ-THF9C-7CG2H",
        "iotenterprise" => "XQQYW-NFFMW-XJPBH-K8732-CKFFD",
        "iotenterprises" => "KBN8V-HFGQ4-MGXVD-347P6-PDQGT",
        "iotenterprisesk" => "N979K-XWD77-YW3GB-HBGH6-D32MH",
        _ => return None,
    })
}

pub fn architecture_attr(dism_arch: &str) -> &'static str {
    match dism_arch.trim().to_ascii_lowercase().as_str() {
        "x86" => "x86",
        "arm64" => "arm64",
        _ => "amd64",
    }
}

pub fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

pub fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

pub fn encode_password(password: &str) -> String {
    let text = format!("{password}Password");
    let bytes: Vec<u8> = text.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    base64(&bytes)
}

fn component(name: &str, arch: &str, body: &str) -> String {
    format!(
        "    <component name=\"{name}\" processorArchitecture=\"{arch}\" publicKeyToken=\"31bf3856ad364e35\" language=\"neutral\" versionScope=\"nonSxS\" xmlns:wcm=\"http://schemas.microsoft.com/WMIConfig/2002/State\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\">\n{body}    </component>\n"
    )
}

fn reg_command(order: u32, command: &str, description: &str) -> String {
    format!(
        "          <RunSynchronousCommand wcm:action=\"add\">\n            <Order>{order}</Order>\n            <Path>{}</Path>\n            <Description>{}</Description>\n          </RunSynchronousCommand>\n",
        xml_escape(command),
        xml_escape(description)
    )
}

fn password_block(indent: &str, password: &str) -> String {
    if password.is_empty() {
        return format!("{indent}<Password>
{indent}  <Value></Value>
{indent}  <PlainText>true</PlainText>
{indent}</Password>
");
    }
    format!(
        "{indent}<Password>
{indent}  <Value>{}</Value>
{indent}  <PlainText>false</PlainText>
{indent}</Password>
",
        encode_password(password)
    )
}

fn windows_pe(p: &UnattendParams, arch: &str) -> String {
    let mut body = String::new();
    if p.bypass_hardware {
        body.push_str("      <RunSynchronous>\n");
        for (i, name) in
            ["BypassTPMCheck", "BypassSecureBootCheck", "BypassRAMCheck", "BypassCPUCheck", "BypassStorageCheck"].iter().enumerate()
        {
            body.push_str(&reg_command(
                i as u32 + 1,
                &format!("reg.exe add HKLM\\SYSTEM\\Setup\\LabConfig /v {name} /t REG_DWORD /d 1 /f"),
                name,
            ));
        }
        body.push_str("      </RunSynchronous>\n");
    }
    if p.lab_auto_disk {
        body.push_str(
            "      <DiskConfiguration>\n        <WillShowUI>OnError</WillShowUI>\n        <Disk wcm:action=\"add\">\n          <DiskID>0</DiskID>\n          <WillWipeDisk>true</WillWipeDisk>\n          <CreatePartitions>\n            <CreatePartition wcm:action=\"add\"><Order>1</Order><Type>EFI</Type><Size>100</Size></CreatePartition>\n            <CreatePartition wcm:action=\"add\"><Order>2</Order><Type>MSR</Type><Size>16</Size></CreatePartition>\n            <CreatePartition wcm:action=\"add\"><Order>3</Order><Type>Primary</Type><Extend>true</Extend></CreatePartition>\n          </CreatePartitions>\n          <ModifyPartitions>\n            <ModifyPartition wcm:action=\"add\"><Order>1</Order><PartitionID>1</PartitionID><Format>FAT32</Format><Label>System</Label></ModifyPartition>\n            <ModifyPartition wcm:action=\"add\"><Order>2</Order><PartitionID>2</PartitionID></ModifyPartition>\n            <ModifyPartition wcm:action=\"add\"><Order>3</Order><PartitionID>3</PartitionID><Format>NTFS</Format><Label>Windows</Label><Letter>C</Letter></ModifyPartition>\n          </ModifyPartitions>\n        </Disk>\n      </DiskConfiguration>\n",
        );
    }
    if let Some(index) = p.pick_edition_index {
        let _ = index;
        body.push_str("      <ImageInstall>\n        <OSImage>\n          <InstallFrom>\n            <MetaData wcm:action=\"add\">\n              <Key>/IMAGE/INDEX</Key>\n              <Value>1</Value>\n            </MetaData>\n          </InstallFrom>\n");
        if p.lab_auto_disk {
            body.push_str("          <InstallTo>\n            <DiskID>0</DiskID>\n            <PartitionID>3</PartitionID>\n          </InstallTo>\n");
        }
        body.push_str("          <WillShowUI>OnError</WillShowUI>\n        </OSImage>\n      </ImageInstall>\n");
    } else if p.lab_auto_disk {
        body.push_str("      <ImageInstall>\n        <OSImage>\n          <InstallTo>\n            <DiskID>0</DiskID>\n            <PartitionID>3</PartitionID>\n          </InstallTo>\n        </OSImage>\n      </ImageInstall>\n");
    }
    body.push_str("      <UserData>\n        <AcceptEula>true</AcceptEula>\n");
    if p.pick_edition_index.is_some() {
        if let Some(key) = generic_key(&p.edition_id) {
            body.push_str(&format!("        <ProductKey>
          <Key>{key}</Key>
        </ProductKey>
"));
        }
    }
    body.push_str("      </UserData>
");
    let mut out = String::new();
    if let Some(o) = &p.skip_oobe {
        let lang = xml_escape(if p.image_language.trim().is_empty() { "en-US" } else { p.image_language.trim() });
        let intl = format!(
            "      <SetupUILanguage>
        <UILanguage>{lang}</UILanguage>
      </SetupUILanguage>
      <InputLocale>{}</InputLocale>
      <SystemLocale>{lang}</SystemLocale>
      <UILanguage>{lang}</UILanguage>
      <UserLocale>{}</UserLocale>
",
            xml_escape(o.input_locale.trim()),
            xml_escape(o.user_locale.trim())
        );
        out.push_str(&component("Microsoft-Windows-International-Core-WinPE", arch, &intl));
    }
    out.push_str(&component("Microsoft-Windows-Setup", arch, &body));
    format!("  <settings pass=\"windowsPE\">
{out}  </settings>
")
}

fn specialize(p: &UnattendParams, arch: &str) -> String {
    let mut components = String::new();
    if p.local_account.is_some() {
        let body = format!(
            "      <RunSynchronous>\n{}      </RunSynchronous>\n",
            reg_command(
                1,
                "reg.exe add HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\OOBE /v BypassNRO /t REG_DWORD /d 1 /f",
                "BypassNRO",
            )
        );
        components.push_str(&component("Microsoft-Windows-Deployment", arch, &body));
    }
    let mut shell = String::new();
    let fields = [
        ("ComputerName", &p.computer_name),
        ("TimeZone", &p.time_zone),
        ("RegisteredOwner", &p.owner),
        ("RegisteredOrganization", &p.organization),
    ];
    for (tag, value) in fields {
        if let Some(v) = value.as_ref().map(|v| v.trim()).filter(|v| !v.is_empty()) {
            shell.push_str(&format!("      <{tag}>{}</{tag}>\n", xml_escape(v)));
        }
    }
    if !shell.is_empty() {
        components.push_str(&component("Microsoft-Windows-Shell-Setup", arch, &shell));
    }
    if components.is_empty() {
        return String::new();
    }
    format!("  <settings pass=\"specialize\">\n{components}  </settings>\n")
}

pub fn time_zone_known(id: &str) -> bool {
    !id.contains('\\') && xos_sys::reg_key_exists(&format!("HKLM\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Time Zones\\{id}"))
}

pub fn computer_name_issue(name: &str) -> Option<String> {
    let n = name.trim();
    if n.is_empty() || n.len() > 15 {
        return Some("The computer name must be 1 to 15 characters long.".to_string());
    }
    if !n.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Some("The computer name can use only letters, digits and hyphens.".to_string());
    }
    if n.chars().all(|c| c.is_ascii_digit()) {
        return Some("The computer name cannot be only digits.".to_string());
    }
    if n.starts_with('-') || n.ends_with('-') {
        return Some("The computer name cannot start or end with a hyphen.".to_string());
    }
    None
}

fn oobe_system(p: &UnattendParams, arch: &str) -> String {
    let mut out = String::from("  <settings pass=\"oobeSystem\">\n");
    if let Some(o) = &p.skip_oobe {
        let lang = if p.image_language.trim().is_empty() { "en-US" } else { p.image_language.trim() };
        let body = format!(
            "      <InputLocale>{}</InputLocale>\n      <SystemLocale>{}</SystemLocale>\n      <UILanguage>{}</UILanguage>\n      <UserLocale>{}</UserLocale>\n",
            xml_escape(o.input_locale.trim()),
            xml_escape(lang),
            xml_escape(lang),
            xml_escape(o.user_locale.trim())
        );
        out.push_str(&component("Microsoft-Windows-International-Core", arch, &body));
    }
    let mut shell = String::new();
    let mut oobe = String::new();
    if p.skip_oobe.is_some() {
        oobe.push_str("        <HideEULAPage>true</HideEULAPage>\n        <HideWirelessSetupInOOBE>true</HideWirelessSetupInOOBE>\n        <HideOEMRegistrationScreen>true</HideOEMRegistrationScreen>\n        <ProtectYourPC>3</ProtectYourPC>\n");
    }
    if p.local_account.is_some() {
        oobe.push_str("        <HideOnlineAccountScreens>true</HideOnlineAccountScreens>\n        <HideLocalAccountScreen>true</HideLocalAccountScreen>\n");
    }
    if !oobe.is_empty() {
        shell.push_str(&format!("      <OOBE>\n{oobe}      </OOBE>\n"));
    }
    if let Some(a) = &p.local_account {
        let user = xml_escape(a.user.trim());
        shell.push_str(&format!(
            "      <UserAccounts>\n        <LocalAccounts>\n          <LocalAccount wcm:action=\"add\">\n            <Name>{user}</Name>\n            <DisplayName>{user}</DisplayName>\n            <Group>Administrators</Group>\n{}          </LocalAccount>\n        </LocalAccounts>\n      </UserAccounts>\n",
            password_block("            ", &a.password)
        ));
        shell.push_str(&format!(
            "      <AutoLogon>\n        <Enabled>true</Enabled>\n        <LogonCount>1</LogonCount>\n        <Username>{user}</Username>\n{}      </AutoLogon>\n",
            password_block("        ", &a.password)
        ));
    }
    shell.push_str("      <FirstLogonCommands>\n        <SynchronousCommand wcm:action=\"add\">\n          <Order>1</Order>\n          <CommandLine>cmd.exe /c \"%WINDIR%\\XOS\\IsoSetup\\FirstLogon.cmd\"</CommandLine>\n          <Description>XOS setup</Description>\n        </SynchronousCommand>\n      </FirstLogonCommands>\n");
    out.push_str(&component("Microsoft-Windows-Shell-Setup", arch, &shell));
    out.push_str("  </settings>\n");
    out
}

pub fn generate(p: &UnattendParams) -> String {
    let arch = architecture_attr(&p.architecture);
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<unattend xmlns=\"urn:schemas-microsoft-com:unattend\">\n{}{}{}</unattend>\n",
        windows_pe(p, arch),
        specialize(p, arch),
        oobe_system(p, arch)
    )
}

pub fn generate_post_install(p: &UnattendParams) -> String {
    let arch = architecture_attr(&p.architecture);
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<unattend xmlns=\"urn:schemas-microsoft-com:unattend\">\n{}{}</unattend>\n",
        specialize(p, arch),
        oobe_system(p, arch)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> UnattendParams {
        UnattendParams {
            architecture: "x64".into(),
            pick_edition_index: None,
            local_account: None,
            bypass_hardware: false,
            skip_oobe: None,
            image_language: "en-US".into(),
            lab_auto_disk: false,
            edition_id: String::new(),
            computer_name: None,
            time_zone: None,
            owner: None,
            organization: None,
        }
    }

    #[test]
    fn machine_settings_in_specialize() {
        let mut p = base();
        assert!(!generate(&p).contains("specialize"));
        p.computer_name = Some("XOS-PC".into());
        p.time_zone = Some("W. Europe Standard Time".into());
        p.owner = Some("A & B".into());
        let x = generate(&p);
        assert_eq!(text_of(&x, "ComputerName"), vec!["XOS-PC"]);
        assert_eq!(text_of(&x, "TimeZone"), vec!["W. Europe Standard Time"]);
        assert_eq!(text_of(&x, "RegisteredOwner"), vec!["A & B"]);
        assert!(!has(&x, "RegisteredOrganization"));
        assert!(!x.contains("BypassNRO"));
        p.local_account = Some(LocalAccount { user: "u".into(), password: String::new() });
        let x = generate(&p);
        assert!(x.contains("BypassNRO") && has(&x, "ComputerName"));
        assert_eq!(x.matches("pass=\"specialize\"").count(), 1);
    }

    #[test]
    fn time_zones_checked_against_the_registry() {
        assert!(time_zone_known("UTC"));
        assert!(!time_zone_known("Nowhere Standard Time"));
        assert!(!time_zone_known("UTC\\..\\x"));
    }

    #[test]
    fn computer_names() {
        assert!(computer_name_issue("XOS-PC").is_none());
        assert!(computer_name_issue("").is_some());
        assert!(computer_name_issue("1234").is_some());
        assert!(computer_name_issue("ABCDEFGHIJKLMNOP").is_some());
        assert!(computer_name_issue("my pc").is_some());
        assert!(computer_name_issue("-pc").is_some());
    }

    fn parse(xml: &str) -> roxmltree::Document<'_> {
        roxmltree::Document::parse(xml).expect("well-formed")
    }

    fn has(xml: &str, tag: &str) -> bool {
        parse(xml).descendants().any(|n| n.tag_name().name() == tag)
    }

    fn text_of(xml: &str, tag: &str) -> Vec<String> {
        parse(xml)
            .descendants()
            .filter(|n| n.tag_name().name() == tag)
            .map(|n| n.text().unwrap_or("").to_string())
            .collect()
    }

    #[test]
    fn minimal_has_eula_and_first_logon_only() {
        let x = generate(&base());
        assert!(has(&x, "AcceptEula"));
        assert!(has(&x, "FirstLogonCommands"));
        assert!(!x.contains("International-Core-WinPE"));
        for t in ["ImageInstall", "ProductKey", "DiskConfiguration", "LocalAccount", "AutoLogon", "InputLocale", "RunSynchronous", "OOBE"] {
            assert!(!has(&x, t), "{t} must be absent");
        }
        assert!(!x.contains("pass=\"specialize\""));
        assert!(x.contains("%WINDIR%\\XOS\\IsoSetup\\FirstLogon.cmd"));
    }

    #[test]
    fn bypass_hardware() {
        let mut p = base();
        p.bypass_hardware = true;
        let x = generate(&p);
        let paths = text_of(&x, "Path");
        assert_eq!(paths.len(), 5);
        assert!(paths.iter().all(|c| c.contains("HKLM\\SYSTEM\\Setup\\LabConfig") && c.ends_with("/d 1 /f")));
        for k in ["BypassTPMCheck", "BypassSecureBootCheck", "BypassRAMCheck", "BypassCPUCheck", "BypassStorageCheck"] {
            assert!(paths.iter().any(|c| c.contains(k)));
        }
    }

    #[test]
    fn edition_picked() {
        let mut p = base();
        p.pick_edition_index = Some(6);
        let x = generate(&p);
        assert!(has(&x, "ImageInstall"));
        assert!(!has(&x, "InstallTo"));
        assert!(!has(&x, "ProductKey"));
        assert_eq!(text_of(&x, "Key"), vec!["/IMAGE/INDEX".to_string()]);
        assert_eq!(text_of(&x, "Value"), vec!["1".to_string()]);
    }

    #[test]
    fn edition_picked_writes_generic_key() {
        let mut p = base();
        p.pick_edition_index = Some(6);
        p.edition_id = "Professional".into();
        let x = generate(&p);
        assert_eq!(text_of(&x, "Key"), vec!["/IMAGE/INDEX".to_string(), "VK7JG-NPHTM-C97JM-9MPGT-3V66T".to_string()]);
        p.edition_id = "ProfessionalN".into();
        assert!(generate(&p).contains("2B87N-8KFHP-DKV6R-Y2C8J-PKCKT"));
        p.edition_id = "IoTEnterpriseS".into();
        assert!(generate(&p).contains("KBN8V-HFGQ4-MGXVD-347P6-PDQGT"));
        p.edition_id = "EnterpriseS".into();
        assert!(generate(&p).contains("M7XTQ-FN8P6-TTKYV-9D4CC-J462D"));
        p.edition_id = "ServerStandard".into();
        assert!(!has(&generate(&p), "ProductKey"));
        let mut q = base();
        q.edition_id = "Professional".into();
        assert!(!has(&generate(&q), "ProductKey"));
    }

    #[test]
    fn edition_id_from_image_name() {
        assert_eq!(edition_id_from_name("Windows 10 Home"), Some("Core"));
        assert_eq!(edition_id_from_name("Windows 11 Pro N for Workstations"), Some("ProfessionalWorkstationN"));
        assert_eq!(edition_id_from_name("Windows 11 Pro"), Some("Professional"));
        assert_eq!(edition_id_from_name("Windows 11 Home Single Language"), Some("CoreSingleLanguage"));
        assert_eq!(edition_id_from_name("Windows 11 IoT Enterprise LTSC"), Some("IoTEnterpriseS"));
        assert_eq!(edition_id_from_name("Windows 11 IoT Enterprise LTSC 2024"), Some("IoTEnterpriseS"));
        assert_eq!(edition_id_from_name("Windows 11 Enterprise LTSC"), Some("EnterpriseS"));
        assert_eq!(edition_id_from_name("Windows 11 Enterprise N LTSC 2024"), Some("EnterpriseSN"));
        assert_eq!(edition_id_from_name("Windows 11 IoT Enterprise"), Some("IoTEnterprise"));
        assert_eq!(edition_id_from_name("Windows 11 Pro Education N"), Some("ProfessionalEducationN"));
        assert_eq!(edition_id_from_name("Windows Server 2025 Standard"), None);
        assert_eq!(edition_id_from_name(""), None);
    }

    #[test]
    fn generic_keys_are_well_formed() {
        for id in [
            "Core", "CoreN", "CoreSingleLanguage", "Professional", "ProfessionalN", "ProfessionalWorkstation", "ProfessionalWorkstationN",
            "Education", "EducationN", "ProfessionalEducation", "ProfessionalEducationN", "Enterprise", "EnterpriseN",
            "EnterpriseS", "EnterpriseSN", "IoTEnterprise", "IoTEnterpriseS", "IoTEnterpriseSK",
        ] {
            let k = generic_key(id).expect(id);
            let groups: Vec<&str> = k.split('-').collect();
            assert_eq!(groups.len(), 5, "{id}");
            assert!(groups.iter().all(|g| g.len() == 5 && g.chars().all(|c| c.is_ascii_alphanumeric())), "{id}");
        }
        assert_eq!(generic_key("professional"), generic_key("Professional"));
        assert_eq!(generic_key(""), None);
    }

    #[test]
    fn local_account() {
        let mut p = base();
        p.local_account = Some(LocalAccount { user: "A&B <c>".into(), password: "pw".into() });
        let x = generate(&p);
        assert!(x.contains("pass=\"specialize\""));
        assert!(x.contains("BypassNRO"));
        assert!(has(&x, "HideOnlineAccountScreens") && has(&x, "HideLocalAccountScreen"));
        assert_eq!(text_of(&x, "Group"), vec!["Administrators".to_string()]);
        assert_eq!(text_of(&x, "Name"), vec!["A&B <c>".to_string()]);
        assert_eq!(text_of(&x, "LogonCount"), vec!["1".to_string()]);
        assert_eq!(text_of(&x, "PlainText"), vec!["false".to_string(), "false".to_string()]);
        assert_eq!(text_of(&x, "LogonCount"), vec!["1".to_string()]);
        let expected = encode_password("pw");
        assert_eq!(text_of(&x, "Value"), vec![expected.clone(), expected]);
        assert!(!x.contains(">pw<"));
    }

    #[test]
    fn empty_password_still_has_password_elements() {
        let mut p = base();
        p.local_account = Some(LocalAccount { user: "user".into(), password: String::new() });
        let x = generate(&p);
        assert!(has(&x, "AutoLogon"));
        assert_eq!(text_of(&x, "PlainText"), vec!["true".to_string(), "true".to_string()]);
        assert_eq!(text_of(&x, "Value"), vec![String::new(), String::new()]);
        assert!(x.contains("<Value></Value>"));
    }

    #[test]
    fn password_encoding_matches_microsoft_convention() {
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64(b"M"), "TQ==");
        assert_eq!(encode_password(""), "UABhAHMAcwB3AG8AcgBkAA==");
    }

    #[test]
    fn skip_oobe() {
        let mut p = base();
        p.skip_oobe = Some(SkipOobe { input_locale: "0407:00000407".into(), user_locale: "de-DE".into() });
        p.image_language = "de-DE".into();
        let x = generate(&p);
        assert_eq!(text_of(&x, "InputLocale"), vec!["0407:00000407".to_string(); 2]);
        assert_eq!(text_of(&x, "UserLocale"), vec!["de-DE".to_string(); 2]);
        assert_eq!(text_of(&x, "UILanguage"), vec!["de-DE".to_string(); 3]);
        assert_eq!(text_of(&x, "SystemLocale"), vec!["de-DE".to_string(); 2]);
        assert!(x.contains("Microsoft-Windows-International-Core-WinPE"));
        let pe_end = x.find("pass=\"oobeSystem\"").unwrap();
        assert!(x[..pe_end].contains("<SetupUILanguage>"));
        for t in ["HideEULAPage", "HideWirelessSetupInOOBE", "HideOEMRegistrationScreen", "ProtectYourPC"] {
            assert!(has(&x, t), "{t}");
        }
        assert_eq!(text_of(&x, "ProtectYourPC"), vec!["3".to_string()]);
        assert!(!has(&x, "HideLocalAccountScreen"));
    }

    #[test]
    fn lab_auto_disk() {
        let mut p = base();
        p.lab_auto_disk = true;
        p.pick_edition_index = Some(1);
        let x = generate(&p);
        assert!(has(&x, "DiskConfiguration") && has(&x, "InstallTo"));
        assert_eq!(text_of(&x, "WillWipeDisk"), vec!["true".to_string()]);
    }

    #[test]
    fn everything_on_is_well_formed() {
        let mut p = base();
        p.architecture = "arm64".into();
        p.bypass_hardware = true;
        p.pick_edition_index = Some(2);
        p.lab_auto_disk = true;
        p.local_account = Some(LocalAccount { user: "x".into(), password: "p\"w".into() });
        p.skip_oobe = Some(SkipOobe { input_locale: "en-US".into(), user_locale: "en-US".into() });
        let x = generate(&p);
        parse(&x);
        assert!(x.contains("processorArchitecture=\"arm64\""));
    }

    #[test]
    fn post_install_has_specialize_and_oobe_without_windows_pe() {
        let mut p = base();
        p.bypass_hardware = true;
        p.pick_edition_index = Some(6);
        p.edition_id = "Professional".into();
        p.local_account = Some(LocalAccount { user: " Khiem ".into(), password: String::new() });
        p.skip_oobe = Some(SkipOobe { input_locale: "en-US".into(), user_locale: "en-US".into() });
        p.time_zone = Some("SE Asia Standard Time".into());
        let x = generate_post_install(&p);
        parse(&x);
        assert!(!x.contains("pass=\"windowsPE\""));
        assert!(x.contains("pass=\"specialize\""));
        assert!(x.contains("pass=\"oobeSystem\""));
        assert!(x.contains("BypassNRO"));
        assert!(has(&x, "HideOnlineAccountScreens") && has(&x, "HideLocalAccountScreen"));
        assert_eq!(text_of(&x, "Name"), vec!["Khiem".to_string()]);
        assert_eq!(text_of(&x, "Username"), vec!["Khiem".to_string()]);
        assert_eq!(text_of(&x, "TimeZone"), vec!["SE Asia Standard Time".to_string()]);
        assert!(x.contains("%WINDIR%\\XOS\\IsoSetup\\FirstLogon.cmd"));
    }
}
