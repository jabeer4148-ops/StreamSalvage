## StreamSalvage v1.0.3

Repair corrupted OBS recordings caused by crashes — locally, on your Windows PC.

### What's new in 1.0.3
- **HEVC (H.265) and AV1 recordings with a missing index can now be repaired**, using a short reference clip. Earlier versions supported only H.264. If 1.0.2 refused your recording, try again with this version.
- **Uncompressed (PCM) sound** is supported with H.264 and HEVC video.
- Recordings with an uneven frame rate or an occasional extra data track can be repaired, and more damage is survived.
- No black window appears during a repair.

### What it repairs
- MP4, MOV and M4V recordings with H.264, HEVC or AV1 video and AAC sound, or PCM sound with H.264 or HEVC
- Recordings cut off by a crash or power loss, using a 10-second reference clip made with the same settings
- Tested with OBS 33.1 recordings made on a PC. Camera, drone and phone recordings have not been tested, and many add data that can prevent a repair
- Opus and ALAC sound, and AAC sound above 48 kHz, are not supported yet

Recovery is not guaranteed. The preview is free, so check it before you buy.

### How to install
1. Download `StreamSalvage_1.0.3_x64-setup.exe`
2. Run the installer (you may see a SmartScreen prompt — click **More info → Run anyway**)
3. Open StreamSalvage and choose your corrupted recording

It installs over an earlier version.

### System requirements
- Windows 10 or later (64-bit)
- 4 GB RAM minimum

### Check your download
Signed with an SSL.com code-signing certificate (Abdul Jabeer Shaik). SHA-256: `0197a1c92c306204c219fc55b646e03d98f102b206e16ef73cdb3d847d2cfb2b`
