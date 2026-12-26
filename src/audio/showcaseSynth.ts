import { SHOWCASE_SYNTH_PROFILES, ShowcaseSynthProfile } from '../data/showcaseTracks';

/**
 * Polyphonic Web Audio ambient synthesizer for built-in showcase tracks.
 * Produces warm low-pass dream-pop chords, soft bass pulse, and crystalline bell arpeggios
 * routed through a real AnalyserNode so the Aurora wallpaper reacts authentically to sound.
 */
export class ShowcaseSynthEngine {
  private ctx: AudioContext | null = null;
  private analyser: AnalyserNode | null = null;
  private masterGain: GainNode | null = null;
  private timerId: number | null = null;
  private profile: ShowcaseSynthProfile = SHOWCASE_SYNTH_PROFILES.midnight_aurora;
  private isPlaying = false;
  private stepIndex = 0;
  private volume = 0.72;

  private ensureContext(): AudioContext {
    if (!this.ctx) {
      const AudioCtx = window.AudioContext || (window as unknown as { webkitAudioContext: typeof AudioContext }).webkitAudioContext;
      this.ctx = new AudioCtx();
      this.masterGain = this.ctx.createGain();
      this.masterGain.gain.value = this.volume * 0.42;

      this.analyser = this.ctx.createAnalyser();
      this.analyser.fftSize = 256;
      this.analyser.smoothingTimeConstant = 0.82;

      this.masterGain.connect(this.analyser);
      this.analyser.connect(this.ctx.destination);
    }
    if (this.ctx.state === 'suspended') {
      void this.ctx.resume();
    }
    return this.ctx;
  }

  public getAnalyser(): AnalyserNode | null {
    return this.analyser;
  }

  public setProfile(profileKey: string) {
    this.profile = SHOWCASE_SYNTH_PROFILES[profileKey] || SHOWCASE_SYNTH_PROFILES.midnight_aurora;
  }

  public setVolume(v: number) {
    this.volume = Math.max(0, Math.min(1, v));
    if (this.masterGain && this.ctx) {
      this.masterGain.gain.setTargetAtTime(this.volume * 0.42, this.ctx.currentTime, 0.06);
    }
  }

  public start(profileKey?: string, startSeconds = 0) {
    if (profileKey) this.setProfile(profileKey);
    const ctx = this.ensureContext();
    this.stopSchedulerOnly();
    this.isPlaying = true;

    const eighthMs = (60 / this.profile.bpm / 2) * 1000;
    this.stepIndex = Math.floor((startSeconds * 1000) / eighthMs);

    const tick = () => {
      if (!this.isPlaying || !this.ctx || !this.masterGain) return;
      const now = ctx.currentTime;
      const step = this.stepIndex;
      const barIndex = Math.floor(step / 16) % this.profile.chords.length;
      const stepInBar = step % 16;
      const beatSec = 60 / this.profile.bpm;

      // Trigger lush warm chord pad on beat 1 of each bar
      if (stepInBar === 0) {
        const chord = this.profile.chords[barIndex];
        this.playPadChord(ctx, chord, now, beatSec * 7.8);
      }

      // Soft warm bass pulse on beats 1 and 3
      if (stepInBar === 0 || stepInBar === 8) {
        const bassFreq = this.profile.bassNotes[barIndex];
        this.playBassPulse(ctx, bassFreq, now, beatSec * 1.9);
      }

      // Gentle crystalline bell arpeggio on alternating eighth steps
      if (stepInBar % 2 === 0 && (stepInBar % 4 === 0 || stepInBar === 6 || stepInBar === 14)) {
        const arpFreq = this.profile.arpNotes[(step / 2) % this.profile.arpNotes.length];
        this.playCrystalBell(ctx, arpFreq, now, beatSec * 1.6);
      }

      this.stepIndex++;
    };

    tick();
    this.timerId = window.setInterval(tick, eighthMs);
  }

  private playPadChord(ctx: AudioContext, freqs: number[], start: number, dur: number) {
    if (!this.masterGain) return;
    const filter = ctx.createBiquadFilter();
    filter.type = 'lowpass';
    filter.frequency.setValueAtTime(620, start);
    filter.frequency.linearRampToValueAtTime(1250, start + dur * 0.45);
    filter.frequency.linearRampToValueAtTime(520, start + dur);
    filter.Q.value = 1.1;

    const chordGain = ctx.createGain();
    chordGain.gain.setValueAtTime(0.0001, start);
    chordGain.gain.linearRampToValueAtTime(0.24 / freqs.length, start + 1.1);
    chordGain.gain.exponentialRampToValueAtTime(0.0008, start + dur);

    filter.connect(chordGain);
    chordGain.connect(this.masterGain);

    freqs.forEach((f, idx) => {
      const osc = ctx.createOscillator();
      osc.type = idx % 2 === 0 ? 'triangle' : 'sine';
      osc.frequency.setValueAtTime(f, start);
      osc.detune.setValueAtTime((idx - 2) * 5.5, start);
      osc.connect(filter);
      osc.start(start);
      osc.stop(start + dur + 0.05);
    });
  }

  private playBassPulse(ctx: AudioContext, freq: number, start: number, dur: number) {
    if (!this.masterGain) return;
    const osc = ctx.createOscillator();
    osc.type = 'sine';
    osc.frequency.setValueAtTime(freq, start);

    const subGain = ctx.createGain();
    subGain.gain.setValueAtTime(0.001, start);
    subGain.gain.linearRampToValueAtTime(0.32, start + 0.08);
    subGain.gain.exponentialRampToValueAtTime(0.001, start + dur);

    osc.connect(subGain);
    subGain.connect(this.masterGain);
    osc.start(start);
    osc.stop(start + dur + 0.05);
  }

  private playCrystalBell(ctx: AudioContext, freq: number, start: number, dur: number) {
    if (!this.masterGain) return;
    const osc = ctx.createOscillator();
    osc.type = 'sine';
    osc.frequency.setValueAtTime(freq, start);

    const bellGain = ctx.createGain();
    bellGain.gain.setValueAtTime(0.0005, start);
    bellGain.gain.linearRampToValueAtTime(0.095, start + 0.03);
    bellGain.gain.exponentialRampToValueAtTime(0.0005, start + dur);

    osc.connect(bellGain);
    bellGain.connect(this.masterGain);
    osc.start(start);
    osc.stop(start + dur + 0.05);
  }

  private stopSchedulerOnly() {
    if (this.timerId !== null) {
      window.clearInterval(this.timerId);
      this.timerId = null;
    }
  }

  public pause() {
    this.isPlaying = false;
    this.stopSchedulerOnly();
  }

  public dispose() {
    this.pause();
    if (this.ctx) {
      void this.ctx.close();
      this.ctx = null;
      this.analyser = null;
      this.masterGain = null;
    }
  }
}
