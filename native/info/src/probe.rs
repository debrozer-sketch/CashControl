
pub fn script() -> String {
    r#"KERNEL=$(uname -r)
ARCH=$(uname -m)
HOST=$(hostname)
OS_TYPE=unknown; OS_VERSION=unknown
case "$(printf '%s' "$KERNEL" | tr '[:upper:]' '[:lower:]')" in
*tinycore*) OS_TYPE=tinycore ;;
*) if test -f /etc/sysconfig/tcedir; then OS_TYPE=tinycore
   elif test -f /etc/lsb-release; then OS_TYPE=ubuntu; fi ;;
esac
if [ "$OS_TYPE" = tinycore ]; then
  V=$(cat /usr/share/doc/tc/release.txt 2>/dev/null)
  if [ -z "$V" ]; then V=$(printf '%s' "$KERNEL" | grep -oE '[0-9]+\.[0-9]+' | head -1); fi
  [ -n "$V" ] && OS_VERSION=$V
elif [ "$OS_TYPE" = ubuntu ]; then
  V=$(grep DISTRIB_RELEASE /etc/lsb-release | cut -d= -f2); [ -n "$V" ] && OS_VERSION=$V
else
  V=$(grep PRETTY_NAME /etc/os-release 2>/dev/null | cut -d= -f2 | tr -d '"'); [ -n "$V" ] && OS_VERSION=$V
fi
CPU_MODEL=$(grep 'model name' /proc/cpuinfo | head -1 | cut -d: -f2 | xargs)
CORES=$(nproc 2>/dev/null || grep -c ^processor /proc/cpuinfo) || CORES=
echo "KERNEL=$KERNEL"; echo "ARCHITECTURE=$ARCH"; echo "HOSTNAME=$HOST"
echo "OS_TYPE=$OS_TYPE"; echo "OS_VERSION=$OS_VERSION"
echo "CPU_MODEL=$CPU_MODEL"; echo "CPU_CORES=$CORES""#
        .to_string()
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Probe {
    pub kernel: Option<String>,
    pub architecture: Option<String>,
    pub hostname: Option<String>,
    pub os_type: Option<String>,
    pub os_version: Option<String>,
    pub cpu_model: Option<String>,
    pub cpu_cores: Option<String>,
}

pub fn parse(stdout: &str) -> Probe {
    let mut probe = Probe::default();
    for line in stdout.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        let field = match key {
            "KERNEL" => &mut probe.kernel,
            "ARCHITECTURE" => &mut probe.architecture,
            "HOSTNAME" => &mut probe.hostname,
            "OS_TYPE" => &mut probe.os_type,
            "OS_VERSION" => &mut probe.os_version,
            "CPU_MODEL" => &mut probe.cpu_model,
            "CPU_CORES" => &mut probe.cpu_cores,
            _ => continue,
        };
        *field = (!value.is_empty()).then(|| value.to_string());
    }
    probe
}
