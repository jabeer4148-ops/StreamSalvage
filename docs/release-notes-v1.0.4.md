## StreamSalvage v1.0.4

Repair MP4 recordings cut off by a crash or power loss — locally, on your Windows PC.

### What's new in 1.0.4
- **GoPro recordings with a missing index can now be repaired**, using a short healthy clip from the same camera with the same settings. Earlier versions refused them.
- **A GoPro reference clip with the wrong frame rate is refused**, with a message that says why. It would make the video play at the wrong speed.
- **The app tells you when a file is mostly empty.** Some devices reserve space before they record, so a large file can hold only a few seconds of video. You now see this next to the free preview, before you buy.

### What it repairs
- MP4, MOV and M4V recordings with H.264, HEVC or AV1 video and AAC sound, or PCM sound with H.264 or HEVC
- Recordings cut off by a crash or power loss, using a short reference clip made with the same settings

### What was tested
- **OBS 33.1**, stopped mid-recording as in a power cut, in H.264, HEVC and AV1
- **GoPro's own sample files** from the Hero5 to Hero8, Karma, Fusion and Max, all H.264, with the index removed. HEVC GoPro files, newer models and files from a real GoPro crash have not been tested
- **One DJI drone recording** from a real crash and **one interrupted Xiaomi 14 phone video**, both H.264. Other drones and phones have not been tested

### Not supported yet
- Opus and ALAC sound, and AAC sound above 48 kHz
- Cameras other than GoPro that store sensor data between all frames

Recovery is not guaranteed. The preview is free, so check it before you buy.

### How to install
1. Download `StreamSalvage_1.0.4_x64-setup.exe`
2. Run the installer (you may see a SmartScreen prompt — click **More info → Run anyway**)
3. Open StreamSalvage and choose your corrupted recording

It installs over an earlier version.

### System requirements
- Windows 10 or later (64-bit)
- 4 GB RAM minimum

### Check your download
Signed with an SSL.com code-signing certificate (Abdul Jabeer Shaik). SHA-256: `e15410dd504b95f4cba095937d3f687f1f87a2b9c89000b4809db8f6969c30f1`
