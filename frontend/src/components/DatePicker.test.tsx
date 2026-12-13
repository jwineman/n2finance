import { fireEvent, render, screen, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { DatePicker } from './DatePicker';

describe('DatePicker', () => {
  it('renders current ISO date on trigger button and opens calendar dialog on click', () => {
    render(
      <DatePicker
        aria-label="Chart start date"
        value="2024-06-15"
        min="2024-06-05"
        max="2024-06-25"
        onChange={vi.fn()}
      />
    );

    const trigger = screen.getByRole('button', { name: 'Chart start date' });
    expect(trigger).toHaveTextContent('2024-06-15');
    expect(trigger).toHaveAttribute('aria-expanded', 'false');

    fireEvent.click(trigger);

    expect(trigger).toHaveAttribute('aria-expanded', 'true');
    const dialog = screen.getByRole('dialog', { name: 'Chart start date calendar' });
    expect(dialog).toBeInTheDocument();

    // Out-of-bounds dates should be disabled; in-bounds dates should be enabled.
    expect(within(dialog).getByRole('button', { name: '2024-06-04' })).toBeDisabled();
    expect(within(dialog).getByRole('button', { name: '2024-06-05' })).toBeEnabled();
    expect(within(dialog).getByRole('button', { name: '2024-06-25' })).toBeEnabled();
    expect(within(dialog).getByRole('button', { name: '2024-06-26' })).toBeDisabled();
  });

  it('calls onChange with selected ISO date and closes the calendar', () => {
    const onChange = vi.fn();
    render(
      <DatePicker
        aria-label="Chart end date"
        value="2024-06-15"
        min="2024-01-01"
        max="2024-12-31"
        onChange={onChange}
      />
    );

    fireEvent.click(screen.getByRole('button', { name: 'Chart end date' }));
    const dialog = screen.getByRole('dialog', { name: 'Chart end date calendar' });

    fireEvent.click(within(dialog).getByRole('button', { name: '2024-06-20' }));

    expect(onChange).toHaveBeenCalledWith('2024-06-20');
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  });

  it('supports jumping months and years via selectors and closing with Escape', () => {
    const onChange = vi.fn();
    render(
      <DatePicker
        aria-label="Splice cutoff date"
        value=""
        placeholder="YYYY-MM-DD"
        onChange={onChange}
      />
    );

    const trigger = screen.getByRole('button', { name: 'Splice cutoff date' });
    expect(trigger).toHaveTextContent('YYYY-MM-DD');

    fireEvent.click(trigger);
    const dialog = screen.getByRole('dialog', { name: 'Splice cutoff date calendar' });

    fireEvent.change(within(dialog).getByLabelText('Year'), { target: { value: '2020' } });
    fireEvent.change(within(dialog).getByLabelText('Month'), { target: { value: '2' } }); // March (0-indexed)

    expect(within(dialog).getByRole('button', { name: '2020-03-16' })).toBeEnabled();

    fireEvent.keyDown(document, { key: 'Escape' });
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  });
});
