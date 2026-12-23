export default function CarmaMark({ size = 64 }: { size?: number }) {
  return (
    <svg
      xmlns="http://www.w3.org/2000/svg"
      width={size}
      height={size}
      viewBox="0 0 512 512"
      role="img"
      aria-label="Carma"
    >
      <rect width="512" height="512" rx="112" fill="#1E2B3A" />
      <path
        d="M317.62 363.6 A124 124 0 1 1 317.62 148.4"
        fill="none"
        stroke="#F3EFE6"
        strokeWidth="44"
        strokeLinecap="round"
      />
      <circle cx="256" cy="256" r="40" fill="#9FBFA9" />
    </svg>
  );
}
