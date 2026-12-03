import parrotUrl from "./parrot.webp";

const ParrotTextLogo = ({
  width,
  className,
}: {
  width?: number | string;
  className?: string;
}) => (
  <img src={parrotUrl} width={width} className={className} alt="Parrot logo" />
);

export default ParrotTextLogo;
