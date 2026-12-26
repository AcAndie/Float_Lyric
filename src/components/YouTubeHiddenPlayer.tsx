import React, { useEffect, useRef } from 'react';
import { Minimize2, Maximize2 } from 'lucide-react';

declare global {
  interface Window {
    YT?: {
      Player: new (
        element: HTMLElement | string,
        config: {
          videoId: string;
          playerVars?: Record<string, number | string>;
          events?: {
            onReady?: (event: { target: YTPlayerInstance }) => void;
            onStateChange?: (event: { data: number; target: YTPlayerInstance }) => void;
          };
        },
      ) => YTPlayerInstance;
      PlayerState?: {
        PLAYING: number;
        PAUSED: number;
        ENDED: number;
        BUFFERING: number;
      };
    };
    onYouTubeIframeAPIReady?: () => void;
  }
}

export interface YTPlayerInstance {
  playVideo: () => void;
  pauseVideo: () => void;
  seekTo: (seconds: number, allowSeekAhead?: boolean) => void;
  getCurrentTime: () => number;
  getDuration: () => number;
  setVolume: (vol: number) => void;
  destroy: () => void;
}

interface YouTubeMiniPlayerProps {
  videoId: string;
  isPlaying: boolean;
  volume: number;
  hudVisible: boolean;
  playerRef: React.MutableRefObject<YTPlayerInstance | null>;
  onStateChange: (playing: boolean) => void;
  onDurationReady: (duration: number) => void;
}

let ytApiPromise: Promise<void> | null = null;

function loadYouTubeIframeApi(): Promise<void> {
  if (window.YT?.Player) return Promise.resolve();
  if (ytApiPromise) return ytApiPromise;

  ytApiPromise = new Promise((resolve) => {
    const existing = document.querySelector('script[src="https://www.youtube.com/iframe_api"]');
    const prevCallback = window.onYouTubeIframeAPIReady;
    window.onYouTubeIframeAPIReady = () => {
      prevCallback?.();
      resolve();
    };
    if (!existing) {
      const tag = document.createElement('script');
      tag.src = 'https://www.youtube.com/iframe_api';
      tag.async = true;
      document.head.appendChild(tag);
    }
  });

  return ytApiPromise;
}

export const YouTubeMiniPlayer: React.FC<YouTubeMiniPlayerProps> = ({
  videoId,
  isPlaying,
  volume,
  hudVisible,
  playerRef,
  onStateChange,
  onDurationReady,
}) => {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const [compact, setCompact] = React.useState(true);
  const readyRef = useRef(false);

  useEffect(() => {
    let cancelled = false;
    readyRef.current = false;

    void loadYouTubeIframeApi().then(() => {
      if (cancelled || !containerRef.current || !window.YT?.Player) return;
      containerRef.current.innerHTML = '';
      const mountEl = document.createElement('div');
      containerRef.current.appendChild(mountEl);

      const instance = new window.YT.Player(mountEl, {
        videoId,
        playerVars: {
          autoplay: 1,
          controls: 1,
          modestbranding: 1,
          rel: 0,
          playsinline: 1,
        },
        events: {
          onReady: (ev) => {
            if (cancelled) return;
            readyRef.current = true;
            playerRef.current = ev.target;
            ev.target.setVolume(Math.round(volume * 100));
            const dur = ev.target.getDuration();
            if (dur > 0) onDurationReady(dur);
            if (isPlaying) ev.target.playVideo();
          },
          onStateChange: (ev) => {
            if (cancelled) return;
            const dur = ev.target.getDuration();
            if (dur > 0) onDurationReady(dur);
            if (ev.data === 1) onStateChange(true);
            else if (ev.data === 2 || ev.data === 0) onStateChange(false);
          },
        },
      });
      playerRef.current = instance;
    });

    return () => {
      cancelled = true;
      readyRef.current = false;
      try {
        playerRef.current?.destroy();
      } catch {
        // Ignore cleanup errors
      }
      playerRef.current = null;
    };
  }, [videoId]);

  useEffect(() => {
    if (!readyRef.current || !playerRef.current) return;
    try {
      playerRef.current.setVolume(Math.round(volume * 100));
    } catch {
      // Ignore
    }
  }, [volume, playerRef]);

  return (
    <div
      className={`fixed right-5 top-20 z-40 overflow-hidden rounded-2xl border border-white/15 bg-slate-950/75 shadow-2xl backdrop-blur-xl transition-all duration-300 ${
        hudVisible ? 'opacity-100 translate-y-0' : 'opacity-0 pointer-events-none -translate-y-2'
      } ${compact ? 'w-[220px]' : 'w-[340px]'}`}
    >
      <div className="flex items-center justify-between border-b border-white/10 px-3 py-1.5 text-xs text-slate-300">
        <span className="truncate font-medium">Trình phát YouTube</span>
        <button
          type="button"
          onClick={() => setCompact((c) => !c)}
          aria-label={compact ? 'Mở rộng trình phát' : 'Thu gọn trình phát'}
          className="rounded-md p-1 text-slate-300 transition-colors hover:bg-white/10 hover:text-white"
        >
          {compact ? <Maximize2 className="h-3.5 w-3.5" /> : <Minimize2 className="h-3.5 w-3.5" />}
        </button>
      </div>
      <div className={`w-full bg-black ${compact ? 'h-[124px]' : 'h-[192px]'}`}>
        <div ref={containerRef} className="h-full w-full [&>iframe]:h-full [&>iframe]:w-full" />
      </div>
    </div>
  );
};
