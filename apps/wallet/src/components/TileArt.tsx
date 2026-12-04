import type { CSSProperties, ReactNode } from "react";

/**
 * A quiet picture in a small tile's lower-right corner: what the tile holds,
 * so a small tile isn't a number on an empty square. It sits behind the
 * tile's words and buttons and can't be tapped.
 */
export function TileArt({ children, tint, className = "" }: { children: ReactNode; tint?: string; className?: string }) {
  return (
    <span className={`tile-art ${className}`} style={tint ? ({ ["--tint"]: tint } as CSSProperties) : undefined} aria-hidden>
      {children}
    </span>
  );
}
