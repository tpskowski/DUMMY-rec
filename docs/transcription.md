# Local transcription

DUMMY:rec runs Faster Whisper XXL on your PC. No API key or audio upload is required.

## Setup

1. [Download Faster Whisper XXL for Windows](https://github.com/Purfview/whisper-standalone-win/releases) and extract the whole archive to a writable folder.
2. Open **Settings → Transcription → Browse** and select `faster-whisper-xxl.exe`.
3. Leave **Device** on **Auto**. Try **Turbo** on NVIDIA or **Small** on CPU. The first run may download the model.
4. Choose the spoken language or let Whisper detect it from the first 30 seconds. Select **Done**.

If CUDA fails, switch to **CPU**. For memory errors, try a smaller model.

## Transcribe

In **Recordings**, select **Transcribe** beside a mix or track. **Transcript** opens the text file saved beside the audio. To run again, rename the existing text file and select **Refresh**.

If saving fails, copy the completed transcript from the path in the error message. Extra files such as transcripts protect the recording folder from deletion in the app.
