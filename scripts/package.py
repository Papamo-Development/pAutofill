"""Build browser packages from the same extension source."""
import json
from pathlib import Path
from zipfile import ZIP_DEFLATED, ZipFile

root = Path(__file__).resolve().parents[1]
source = root / "extension"
output = root / "dist"
output.mkdir(exist_ok=True)
for browser in ("chrome", "firefox"):
    manifest = json.loads((source / "manifest.json").read_text())
    if browser == "firefox":
        manifest["background"] = {"scripts": ["match.js", "totp.js", "vault.js", "background.js"]}
        manifest["browser_specific_settings"] = {
            "gecko": {
                "id": "autofill@papamo.dev",
                "strict_min_version": "140.0",
                "data_collection_permissions": {
                    "required": [
                        "authenticationInfo",
                        "personallyIdentifyingInfo",
                        "browsingActivity",
                    ]
                },
            }
        }
    with ZipFile(output / f"pautofill-{browser}.zip", "w", ZIP_DEFLATED) as archive:
        archive.writestr("manifest.json", json.dumps(manifest, indent=2))
        for asset in sorted(source.iterdir()):
            if asset.is_file() and asset.name != "manifest.json":
                archive.write(asset, asset.name)
