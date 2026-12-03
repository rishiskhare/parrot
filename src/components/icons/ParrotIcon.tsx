import parrotIcon from "./parrot-icon.webp";

const ParrotIcon = ({
  width,
  height,
}: {
  width?: number | string;
  height?: number | string;
}) => <img src={parrotIcon} width={width} height={height} alt="Parrot" />;

export default ParrotIcon;
