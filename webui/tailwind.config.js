/** @type {import('tailwindcss').Config} */
export default {
  darkMode: 'class',
  content: ['./index.html', './src/**/*.{ts,tsx}'],
  theme: {
    extend: {
      colors: {
        border: 'hsl(216 26% 18%)',
        input: 'hsl(216 26% 22%)',
        ring: 'hsl(210 55% 72%)',
        background: 'hsl(218 40% 5%)',
        foreground: 'hsl(212 36% 93%)',
        surface: 'hsl(217 33% 9%)',
        brand: {
          DEFAULT: 'hsl(208 58% 74%)',
          soft: 'hsl(212 32% 15%)',
        },
        primary: {
          DEFAULT: 'hsl(211 44% 90%)',
          foreground: 'hsl(218 45% 9%)',
        },
        secondary: {
          DEFAULT: 'hsl(215 28% 14%)',
          foreground: 'hsl(212 30% 90%)',
        },
        muted: {
          DEFAULT: 'hsl(216 27% 12%)',
          foreground: 'hsl(213 18% 61%)',
        },
        accent: {
          DEFAULT: 'hsl(214 29% 16%)',
          foreground: 'hsl(212 36% 95%)',
        },
        destructive: {
          DEFAULT: 'hsl(2 62% 50%)',
          foreground: 'hsl(0 0% 98%)',
        },
        card: {
          DEFAULT: 'hsl(218 34% 8%)',
          foreground: 'hsl(212 36% 93%)',
        },
        popover: {
          DEFAULT: 'hsl(217 32% 10%)',
          foreground: 'hsl(212 36% 93%)',
        },
      },
      borderRadius: {
        lg: '0.5rem',
        md: '0.375rem',
        sm: '0.25rem',
      },
      boxShadow: {
        panel: '0 1px 0 hsl(210 40% 80% / 0.03), 0 20px 45px -35px hsl(0 0% 0% / 0.9)',
        overlay: '0 30px 70px -25px hsl(0 0% 0% / 0.85)',
      },
    },
  },
  plugins: [],
}
