import { TrackSession } from '../types/lyrics';
import { parseLrcToBubbles } from '../utils/lrcParser';

export interface ShowcaseSynthProfile {
  key: string;
  bpm: number;
  chords: number[][];
  arpNotes: number[];
  bassNotes: number[];
}

export const SHOWCASE_SYNTH_PROFILES: Record<string, ShowcaseSynthProfile> = {
  midnight_aurora: {
    key: 'midnight_aurora',
    bpm: 84,
    chords: [
      [220.0, 261.63, 329.63, 392.0, 493.88],
      [174.61, 220.0, 261.63, 329.63, 392.0],
      [261.63, 329.63, 392.0, 493.88, 587.33],
      [196.0, 246.94, 293.66, 329.63, 440.0],
    ],
    arpNotes: [523.25, 659.25, 783.99, 987.77, 880.0, 659.25, 587.33, 493.88],
    bassNotes: [110.0, 87.31, 130.81, 98.0],
  },
  starlight_drift: {
    key: 'starlight_drift',
    bpm: 92,
    chords: [
      [164.81, 246.94, 293.66, 369.99, 493.88],
      [130.81, 196.0, 246.94, 329.63, 392.0],
      [196.0, 246.94, 293.66, 369.99, 493.88],
      [146.83, 220.0, 293.66, 329.63, 440.0],
    ],
    arpNotes: [493.88, 587.33, 739.99, 987.77, 783.99, 659.25, 587.33, 440.0],
    bassNotes: [82.41, 65.41, 98.0, 73.42],
  },
  glass_horizon: {
    key: 'glass_horizon',
    bpm: 78,
    chords: [
      [146.83, 220.0, 261.63, 329.63, 349.23],
      [116.54, 174.61, 220.0, 293.66, 349.23],
      [174.61, 220.0, 261.63, 329.63, 440.0],
      [130.81, 196.0, 293.66, 329.63, 392.0],
    ],
    arpNotes: [587.33, 523.25, 440.0, 659.25, 698.46, 587.33, 523.25, 440.0],
    bassNotes: [73.42, 58.27, 87.31, 65.41],
  },
};

// Enhanced LRC (Word-by-Word <mm:ss.xx>) showcase for crisp per-word illumination
const MIDNIGHT_AURORA_ENHANCED_LRC = `
[00:01.00] <00:01.00> Đêm <00:01.65> buông <00:02.25> nhẹ, <00:03.10> trên <00:03.75> miền <00:04.40> cực <00:05.05> quang <00:05.60> xanh
[00:06.40] <00:06.40> Từng <00:07.00> giọt <00:07.65> sáng, <00:08.45> lơ <00:09.10> lửng <00:09.75> giữa <00:10.35> bầu <00:10.95> trời
[00:11.80] <00:11.80> Nhịp <00:12.40> tim <00:13.00> khẽ <00:13.60> trôi, <00:14.40> theo <00:15.05> làn <00:15.70> mây <00:16.30> lấp <00:16.85> lánh
[00:17.60] <00:17.60> Nghe <00:18.25> thanh <00:18.90> âm, <00:19.70> ngân <00:20.35> vang <00:21.00> trong <00:21.65> im <00:22.25> lặng
[00:23.10] <00:23.10> Dải <00:23.75> ánh <00:24.40> sáng, <00:25.25> trượt <00:25.95> nhẹ <00:26.60> qua <00:27.25> từng <00:27.90> chữ
[00:28.70] <00:28.70> Nối <00:29.35> câu <00:30.00> hát, <00:30.85> liền <00:31.50> mạch <00:32.20> giữa <00:32.90> màn <00:33.55> đêm
[00:34.40] <00:34.40> Gió <00:35.05> đêm <00:35.70> nay, <00:36.55> như <00:37.20> ru <00:37.85> lòng <00:38.50> chậm <00:39.15> lại
[00:40.00] <00:40.00> Sắc <00:40.65> lam <00:41.30> ngọc, <00:42.15> khẽ <00:42.80> trôi <00:43.45> trên <00:44.10> không <00:44.75> gian
[00:45.60] <00:45.60> Cứ <00:46.25> thả <00:46.90> hồn, <00:47.75> theo <00:48.40> từng <00:49.05> nhịp <00:49.70> thở
[00:50.60] <00:50.60> Để <00:51.25> lời <00:51.90> nhạc, <00:52.75> sáng <00:53.40> mãi <00:54.10> như <00:54.75> vì <00:55.40> sao
[00:56.40] <00:56.40> Trong <00:57.10> khoảnh <00:57.80> khắc, <00:58.70> chỉ <00:59.35> còn <01:00.00> ta <01:00.70> với <01:01.35> nhạc
`;

const STARLIGHT_DRIFT_ENHANCED_LRC = `
[00:01.00] <00:01.00> Floating <00:01.70> softly, <00:02.60> through <00:03.20> the <00:03.75> northern <00:04.50> sky
[00:05.60] <00:05.60> Silver <00:06.30> ribbons, <00:07.25> glowing <00:08.05> in <00:08.55> the <00:09.10> dark
[00:10.30] <00:10.30> Every <00:11.00> whisper, <00:11.95> rises <00:12.75> like <00:13.30> a <00:13.85> tide
[00:15.00] <00:15.00> Chasing <00:15.75> echoes, <00:16.70> of <00:17.20> a <00:17.75> quiet <00:18.45> spark
[00:19.80] <00:19.80> Watch <00:20.45> the <00:20.95> starlight, <00:21.95> glide <00:22.65> from <00:23.25> word <00:23.85> to <00:24.35> word
[00:25.60] <00:25.60> Painting <00:26.35> rhythms, <00:27.30> across <00:28.05> the <00:28.60> silent <00:29.30> room
[00:30.60] <00:30.60> Hold <00:31.25> the <00:31.75> moment, <00:32.75> let <00:33.30> the <00:33.85> colors <00:34.60> breathe
[00:35.80] <00:35.80> Emerald <00:36.60> waves, <00:37.55> beneath <00:38.30> a <00:38.80> velvet <00:39.55> moon
[00:40.80] <00:40.80> Follow <00:41.55> closely, <00:42.50> where <00:43.15> the <00:43.65> light <00:44.30> will <00:44.95> lead
[00:46.20] <00:46.20> Lost <00:46.95> together, <00:47.95> in <00:48.50> an <00:49.05> endless <00:49.85> tune
`;

const GLASS_HORIZON_LRC = `
[00:01.20] Mưa thôi rơi, ngoài khung cửa thủy tinh
[00:06.80] Thành phố ngủ, trong ánh đèn dịu nhẹ
[00:12.60] Bật bản nhạc cũ, lòng bỗng thấy thênh thang
[00:18.40] Từng câu hát, trôi lên như sương khói
[00:24.20] Chẳng cần vội vã, chẳng cần đi đâu xa
[00:30.00] Chỉ ngồi đây, nhìn đốm sáng ngân nga
[00:35.80] Qua từng nhịp phách, chạm vào miền ký ức
[00:41.60] Nơi bầu trời, rực rỡ sắc cực quang
[00:47.50] Rồi màn đêm, dịu dàng ôm lấy ta
[00:53.40] Giai điệu ấy, còn vang mãi không phai
`;

export const SHOWCASE_TRACKS: TrackSession[] = [
  {
    id: 'showcase-midnight-aurora',
    title: 'Đêm Cực Quang',
    artist: 'LumiLyric Enhanced LRC',
    sourceType: 'showcase',
    showcaseKey: 'midnight_aurora',
    duration: 64,
    rawLrc: MIDNIGHT_AURORA_ENHANCED_LRC.trim(),
    bubbles: parseLrcToBubbles(MIDNIGHT_AURORA_ENHANCED_LRC, 64),
    syncQuality: 'word_synced',
  },
  {
    id: 'showcase-starlight-drift',
    title: 'Starlight Drift',
    artist: 'Aurora Glass Enhanced LRC',
    sourceType: 'showcase',
    showcaseKey: 'starlight_drift',
    duration: 54,
    rawLrc: STARLIGHT_DRIFT_ENHANCED_LRC.trim(),
    bubbles: parseLrcToBubbles(STARLIGHT_DRIFT_ENHANCED_LRC, 54),
    syncQuality: 'word_synced',
  },
  {
    id: 'showcase-glass-horizon',
    title: 'Khung Cửa Thủy Tinh',
    artist: 'LumiLyric Line Sync',
    sourceType: 'showcase',
    showcaseKey: 'glass_horizon',
    duration: 60,
    rawLrc: GLASS_HORIZON_LRC.trim(),
    bubbles: parseLrcToBubbles(GLASS_HORIZON_LRC, 60),
    syncQuality: 'synced',
  },
];
