// The lens samples this element's background when it hands the selection back
// to the DOM. Keep the same material in previews, navigation and real controls.
export function NavHighlight({ roundedRect = false }: { roundedRect?: boolean }) {
  return (
    <span
      aria-hidden="true"
      data-glass-highlight=""
      className={`nf-nav-highlight absolute inset-0 [[data-glass-moving]_&]:opacity-0 ${roundedRect ? "rounded-[14px]" : "rounded-full"}`}
    />
  );
}
