## StreamSalvage v1.0.2

Repair corrupted OBS MP4 recordings caused by crashes — locally, on your Windows PC.

### What's new in 1.0.2
- **Recordings with a missing index can now be repaired.** Earlier versions could not rebuild a missing index ("moov atom not found"), even with a reference file. If 1.0.1 failed on your recording, try again with this version.
- A reference file that doesn't match your recording is now reported, instead of producing a broken file.
- Your saved license key is kept when you are offline or the license server has a problem.

### What it repairs
- MP4, MOV and M4V recordings with H.264 video and AAC sound, the OBS default
- Recordings cut off by a crash or power loss, using a 10-second reference clip made with the same settings
- HEVC (H.265) and AV1 recordings with a missing index are not supported yet

### How to install
1. Download `StreamSalvage_1.0.2_x64-setup.exe`
2. Run the installer (you may see a SmartScreen prompt — click **More info → Run anyway**)
3. Open StreamSalvage and drag in your corrupted MP4

### System requirements
- Windows 10 or later (64-bit)
- 4 GB RAM minimum

### Check your download
Signed with an SSL.com code-signing certificate (Abdul Jabeer Shaik). SHA-256: `8ad5eda29ca380060dc0fd32a045a03165c85fe19b92ba15cc72f09842cbe4ea`
