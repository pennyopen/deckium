# SPDX-License-Identifier: MPL-2.0
"""Build a dependency-free VSIX from Deckium's two embedded extension files."""
import json
from pathlib import Path
import sys
import zipfile

directory = Path(sys.argv[1])
package = json.loads((directory / 'package.json').read_text())
with zipfile.ZipFile(directory / 'deckium.vsix', 'w') as archive:
    for name in ('package.json', 'extension.js'):
        archive.write(directory / name, 'extension/' + name)
    archive.writestr('[Content_Types].xml', """<?xml version="1.0"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="json" ContentType="application/json"/>
  <Default Extension="js" ContentType="application/javascript"/>
  <Default Extension="vsixmanifest" ContentType="text/xml"/>
</Types>""")
    archive.writestr('extension.vsixmanifest', f"""<?xml version="1.0"?>
<PackageManifest Version="2.0.0" xmlns="http://schemas.microsoft.com/developer/vsx-schema/2011">
  <Metadata>
    <Identity Language="en-US" Id="deckium" Publisher="deckium" Version="{package['version']}"/>
    <DisplayName>Deckium</DisplayName>
    <Description>Connect VS Code to Deckium</Description>
    <Properties>
      <Property Id="Microsoft.VisualStudio.Code.Engine" Value="{package['engines']['vscode']}"/>
      <Property Id="Microsoft.VisualStudio.Code.ExtensionKind" Value="ui"/>
    </Properties>
  </Metadata>
  <Installation><InstallationTarget Id="Microsoft.VisualStudio.Code"/></Installation>
  <Assets><Asset Type="Microsoft.VisualStudio.Code.Manifest" Path="extension/package.json" Addressable="true"/></Assets>
</PackageManifest>""")
