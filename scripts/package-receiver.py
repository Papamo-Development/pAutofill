"""Package the standalone receiver and its corresponding source from release inputs."""
import argparse
import gzip
import io
import tarfile
from pathlib import Path

root = Path(__file__).resolve().parents[1]
parser = argparse.ArgumentParser()
parser.add_argument("output", type=Path)
parser.add_argument("--binary", type=Path, help="standalone Linux x86-64 release executable")
args = parser.parse_args()
files = {name: (root / "receiver" / name).read_bytes() for name in (
    "Cargo.toml", "Cargo.lock", "README.md", "src/main.rs", "src/schema.sql",
    "src/mail.rs", "src/smtp.rs", "src/delivery.rs")}
files["LICENSE"] = (root / "LICENSE").read_bytes()
files["src/hosted.rs"] = b'compile_error!("Build this standalone receiver with its default features.");\n'
if args.binary:
    files["pautofill-receiver"] = args.binary.read_bytes()

with args.output.open("wb") as output, gzip.GzipFile(fileobj=output, mode="wb", filename="", mtime=0) as gz:
    with tarfile.open(fileobj=gz, mode="w") as archive:
        for name, data in sorted(files.items()):
            info = tarfile.TarInfo("pautofill-receiver/" + name)
            info.size = len(data)
            info.mode = 0o755 if name == "pautofill-receiver" else 0o644
            archive.addfile(info, io.BytesIO(data))
