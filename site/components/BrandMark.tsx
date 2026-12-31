export function BrandMark({ className = "h-8 w-8" }: { className?: string }) {
  return (
    <svg
      viewBox="0 0 28 28"
      className={className}
      aria-hidden="true"
      fill="none"
    >
      <rect
        x="2"
        y="2"
        width="24"
        height="24"
        rx="7"
        fill="currentColor"
        opacity="0.16"
      />
      <rect
        x="2.75"
        y="2.75"
        width="22.5"
        height="22.5"
        rx="6.25"
        stroke="currentColor"
        strokeWidth="1.2"
        opacity="0.35"
      />
      <path
        d="M8 9h12M14 9v10M9 19c2-1 4-3 5-5 1 2 3 4 5 5"
        stroke="currentColor"
        strokeWidth="2"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
  );
}
