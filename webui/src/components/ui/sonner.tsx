import { Toaster as SonnerToaster } from 'sonner'

export function Toaster() {
  return (
    <SonnerToaster
      theme="dark"
      position="bottom-right"
      toastOptions={{
        style: {
          background: 'hsl(217 32% 10%)',
          border: '1px solid hsl(216 26% 20%)',
          color: 'hsl(212 36% 93%)',
          boxShadow: '0 18px 40px -18px hsl(0 0% 0% / 0.8)',
        },
      }}
    />
  )
}

export { toast } from 'sonner'
