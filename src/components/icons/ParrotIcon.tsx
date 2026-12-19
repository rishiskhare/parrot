import type { CSSProperties } from "react";
import parrotIcon from "./parrot-icon.webp";

/**
 * Parrot line icon drawn in the current text color, like the lucide icons
 * beside it. The image's opaque lines are used as a mask over currentColor,
 * so the icon follows light and dark mode, hover and active states.
 */
const ParrotIcon = ({
  width = 24,
  height = 24,
  className,
}: {
  width?: number | string;
  height?: number | string;
  className?: string;
}) => {
  const mask = `url("${parrotIcon}")`;
  const style: CSSProperties = {
    display: "inline-block",
    width,
    height,
    backgroundColor: "currentColor",
    // Forced colors mode (Windows contrast themes) would replace the
    // background color and hide the icon. currentColor still follows the
    // forced text color inherited from the parent.
    forcedColorAdjust: "none",
    maskImage: mask,
    maskSize: "contain",
    maskRepeat: "no-repeat",
    maskPosition: "center",
    WebkitMaskImage: mask,
    WebkitMaskSize: "contain",
    WebkitMaskRepeat: "no-repeat",
    WebkitMaskPosition: "center",
  };

  return <span aria-hidden="true" className={className} style={style} />;
};

export default ParrotIcon;
