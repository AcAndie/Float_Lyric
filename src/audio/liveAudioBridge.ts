export type LiveCaptureSource = 'tab' | 'mic';

export interface LiveBridgeCallbacks {
  onStatus: (status: 'connecting' | 'listening' | 'stopped' | 'error', message?: string) => void;
  onInterimText: (text: string) => void;
  onFinalText: (text: string) => void;
}

function downsampleTo16kPcmBase64(input: Float32Array, inputSampleRate: number): string {
  const targetRate = 16000;
  let samples: Float32Array;

  if (inputSampleRate === targetRate) {
    samples = input;
  } else {
    const ratio = inputSampleRate / targetRate;
    const outLength = Math.max(1, Math.floor(input.length / ratio));
    samples = new Float32Array(outLength);
    for (let i = 0; i < outLength; i++) {
      const start = Math.floor(i * ratio);
      const end = Math.min(input.length, Math.floor((i + 1) * ratio));
      let sum = 0;
      let count = 0;
      for (let j = start; j < end; j++) {
        sum += input[j];
        count++;
      }
      samples[i] = count > 0 ? sum / count : 0;
    }
  }

  const buffer = new ArrayBuffer(samples.length * 2);
  const view = new DataView(buffer);
  for (let i = 0; i < samples.length; i++) {
    const clamped = Math.max(-1, Math.min(1, samples[i]));
    view.setInt16(i * 2, clamped < 0 ? clamped * 0x8000 : clamped * 0x7fff, true);
  }

  const bytes = new Uint8Array(buffer);
  let binary = '';
  const chunkSize = 0x8000;
  for (let i = 0; i < bytes.length; i += chunkSize) {
    binary += String.fromCharCode(...bytes.subarray(i, i + chunkSize));
  }
  return btoa(binary);
}

/**
 * Captures system/tab audio or microphone input like Wallpaper Engine,
 * exposes a live AnalyserNode for 60fps audio reactivity, and streams
 * 16kHz PCM over WebSocket (/ws/live) to Gemini Live transcription.
 */
export class LiveAudioBridge {
  private stream: MediaStream | null = null;
  private audioCtx: AudioContext | null = null;
  private analyser: AnalyserNode | null = null;
  private processor: ScriptProcessorNode | null = null;
  private ws: WebSocket | null = null;
  private active = false;

  public getAnalyser(): AnalyserNode | null {
    return this.analyser;
  }

  public async start(source: LiveCaptureSource, callbacks: LiveBridgeCallbacks): Promise<void> {
    this.stop();
    callbacks.onStatus('connecting', 'Đang kết nối nguồn âm thanh...');

    try {
      if (source === 'tab') {
        if (!navigator.mediaDevices?.getDisplayMedia) {
          throw new Error('Trình duyệt hiện tại không hỗ trợ bắt âm thanh tab/hệ thống.');
        }
        this.stream = await navigator.mediaDevices.getDisplayMedia({
          video: true,
          audio: {
            echoCancellation: false,
            noiseSuppression: false,
            autoGainControl: false,
          } as MediaTrackConstraints,
        });
        if (this.stream.getAudioTracks().length === 0) {
          this.stop();
          callbacks.onStatus(
            'error',
            'Bạn chưa tích chọn "Chia sẻ âm thanh tab / hệ thống" trong hộp thoại. Hãy thử lại và bật tùy chọn âm thanh.',
          );
          return;
        }
        // Stop unneeded video track immediately so browser doesn't waste GPU encoding screen video
        this.stream.getVideoTracks().forEach((track) => track.stop());
      } else {
        if (!navigator.mediaDevices?.getUserMedia) {
          throw new Error('Trình duyệt không hỗ trợ truy cập Micro.');
        }
        this.stream = await navigator.mediaDevices.getUserMedia({
          audio: {
            echoCancellation: false,
            noiseSuppression: false,
            autoGainControl: true,
          },
        });
      }
    } catch (err) {
      const msg =
        err instanceof DOMException && err.name === 'NotAllowedError'
          ? 'Bạn đã từ chối quyền thu âm. Hãy cho phép để hình nền bắt nhịp nhạc trực tiếp.'
          : err instanceof Error
            ? err.message
            : 'Không thể khởi tạo nguồn bắt âm thanh.';
      callbacks.onStatus('error', msg);
      return;
    }

    const AudioCtx =
      window.AudioContext || (window as unknown as { webkitAudioContext: typeof AudioContext }).webkitAudioContext;
    this.audioCtx = new AudioCtx();
    const mediaSource = this.audioCtx.createMediaStreamSource(this.stream);

    this.analyser = this.audioCtx.createAnalyser();
    this.analyser.fftSize = 256;
    this.analyser.smoothingTimeConstant = 0.8;

    // Silent sink node so ScriptProcessorNode ticks without echoing mic audio to speakers
    const silentGain = this.audioCtx.createGain();
    silentGain.gain.value = 0;

    this.processor = this.audioCtx.createScriptProcessor(4096, 1, 1);
    mediaSource.connect(this.analyser);
    this.analyser.connect(this.processor);
    this.processor.connect(silentGain);
    silentGain.connect(this.audioCtx.destination);

    this.active = true;

    // Stop cleanly if user clicks "Stop sharing" in browser chrome
    this.stream.getAudioTracks().forEach((track) => {
      track.onended = () => {
        this.stop();
        callbacks.onStatus('stopped', 'Đã dừng chia sẻ âm thanh.');
      };
    });

    // Connect WebSocket to server-side Gemini Live transcription bridge
    const wsProtocol = window.location.protocol === 'https:' ? 'wss:' : 'ws:';
    const wsUrl = `${wsProtocol}//${window.location.host}/ws/live`;
    this.ws = new WebSocket(wsUrl);

    this.ws.onopen = () => {
      callbacks.onStatus('listening', 'Đang lắng nghe nhịp nhạc & nhận diện lời trực tiếp');
    };

    this.ws.onmessage = (event) => {
      try {
        const msg = JSON.parse(event.data as string) as {
          type?: string;
          text?: string;
          message?: string;
        };
        if (msg.type === 'interim' && msg.text) {
          callbacks.onInterimText(msg.text);
        } else if (msg.type === 'final' && msg.text) {
          callbacks.onFinalText(msg.text);
        } else if (msg.type === 'error' && msg.message) {
          // Keep audio reactivity running even if AI transcription encounters an error
          callbacks.onStatus('error', msg.message);
        }
      } catch {
        // Ignore malformed server events
      }
    };

    this.ws.onerror = () => {
      if (this.active) {
        callbacks.onStatus(
          'error',
          'Nền cực quang vẫn đang bắt nhịp nhạc, nhưng kết nối nhận diện lời tạm gián đoạn.',
        );
      }
    };

    const sampleRate = this.audioCtx.sampleRate;
    this.processor.onaudioprocess = (e) => {
      if (!this.active || !this.ws || this.ws.readyState !== WebSocket.OPEN) return;
      const channelData = e.inputBuffer.getChannelData(0);
      const base64Pcm = downsampleTo16kPcmBase64(channelData, sampleRate);
      this.ws.send(JSON.stringify({ audio: base64Pcm }));
    };
  }

  public stop() {
    this.active = false;
    if (this.processor) {
      this.processor.onaudioprocess = null;
      this.processor.disconnect();
      this.processor = null;
    }
    if (this.ws) {
      try {
        this.ws.close();
      } catch {
        // Ignore
      }
      this.ws = null;
    }
    if (this.stream) {
      this.stream.getTracks().forEach((t) => t.stop());
      this.stream = null;
    }
    if (this.audioCtx) {
      void this.audioCtx.close();
      this.audioCtx = null;
    }
    this.analyser = null;
  }
}
