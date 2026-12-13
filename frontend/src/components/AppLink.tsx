import type { ComponentPropsWithoutRef } from 'react';

interface AppLinkProps extends Omit<ComponentPropsWithoutRef<'a'>, 'onClick'> {
  readonly href: string;
  readonly onNavigate: () => void;
}

export function AppLink({ href, onNavigate, ...rest }: AppLinkProps) {
  return (
    <a
      {...rest}
      href={href}
      onClick={(e) => {
        if (e.defaultPrevented) return;
        if (e.button === 0 && !e.metaKey && !e.ctrlKey && !e.shiftKey && !e.altKey) {
          e.preventDefault();
          onNavigate();
        }
      }}
    />
  );
}
