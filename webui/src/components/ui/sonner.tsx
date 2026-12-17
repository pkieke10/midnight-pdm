import { Toaster as SonnerToaster } from 'sonner'

export function Toaster() {
  return (
    <SonnerToaster
      theme="dark"
      position="top-right"
      toastOptions={{
        style: {
          background: 'hsl(240 8% 9%)',
          border: '1px solid hsl(240 4% 16%)',
          color: 'hsl(0 0% 92%)',
        },
      }}
    />
  )
}

export { toast } from 'sonner'
