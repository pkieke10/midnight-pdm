/** @type {import('tailwindcss').Config} */
export default {
  darkMode: 'class',
  content: ['./index.html', './src/**/*.{ts,tsx}'],
  theme: {
    extend: {
      colors: {
        border: 'hsl(240 4% 16%)',
        input: 'hsl(240 4% 16%)',
        ring: 'hsl(262 83% 58%)',
        background: 'hsl(240 10% 4%)',
        foreground: 'hsl(0 0% 92%)',
        primary: {
          DEFAULT: 'hsl(262 83% 58%)',
          foreground: 'hsl(0 0% 98%)',
        },
        secondary: {
          DEFAULT: 'hsl(240 4% 14%)',
          foreground: 'hsl(0 0% 92%)',
        },
        muted: {
          DEFAULT: 'hsl(240 4% 12%)',
          foreground: 'hsl(240 5% 64%)',
        },
        accent: {
          DEFAULT: 'hsl(240 4% 16%)',
          foreground: 'hsl(0 0% 92%)',
        },
        destructive: {
          DEFAULT: 'hsl(0 62% 45%)',
          foreground: 'hsl(0 0% 98%)',
        },
        card: {
          DEFAULT: 'hsl(240 8% 7%)',
          foreground: 'hsl(0 0% 92%)',
        },
        popover: {
          DEFAULT: 'hsl(240 8% 9%)',
          foreground: 'hsl(0 0% 92%)',
        },
      },
      borderRadius: {
        lg: '0.5rem',
        md: '0.375rem',
        sm: '0.25rem',
      },
    },
  },
  plugins: [],
}
