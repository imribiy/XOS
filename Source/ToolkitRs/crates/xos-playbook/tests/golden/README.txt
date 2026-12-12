custom.yml.json is the PyYAML parse of Source\Playbook\Configuration\custom.yml
(every scalar a string, tag name without "!" and trailing ":"). The Rust parser
must produce the identical list.

Regenerate (needs Python with PyYAML; run from the Rust workspace root, Source\ToolkitRs):

  python -m venv <venvdir>
  <venvdir>\Scripts\python.exe -m pip install pyyaml
  <venvdir>\Scripts\python.exe -I crates\xos-playbook\tests\golden\golden_yaml.py ..\Playbook\Configuration\custom.yml crates\xos-playbook\tests\golden\custom.yml.json

plan-default.txt is the plan text for the shipped playbook with the default
options of playbook.conf. Regenerate after an intended playbook or renderer
change (PowerShell: $env:XOS_UPDATE_GOLDEN = '1'; cargo test -p xos-playbook):

  XOS_UPDATE_GOLDEN=1 cargo test -p xos-playbook --test engine plan_of_default_options_equals_golden

The tests write the shipped version in the boot entry name as XOS-Playbook-V*,
so a release does not change either file.
