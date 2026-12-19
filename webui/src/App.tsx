import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { AuthProvider, useAuth } from './lib/auth'
import { Toaster } from './components/ui/sonner'
import LoginPage from './pages/Login'
import Layout from './pages/Layout'

const queryClient = new QueryClient({
  defaultOptions: {
    queries: {
      retry: 1,
      refetchOnWindowFocus: false,
      staleTime: 10_000,
    },
  },
})

function Gate() {
  const { user, loading } = useAuth()
  if (loading) {
    return (
      <div className="flex min-h-screen flex-col items-center justify-center gap-4 bg-background">
        <img
          src="/ui/logo.svg"
          alt=""
          className="h-14 w-14 rounded-xl border border-input/60 opacity-90 shadow-panel"
        />
        <div className="h-1 w-28 overflow-hidden rounded-full bg-muted" aria-hidden="true">
          <div className="h-full w-1/2 animate-pulse rounded-full bg-brand/70" />
        </div>
        <span className="text-xs text-muted-foreground" role="status">
          Loading console…
        </span>
      </div>
    )
  }
  return user ? <Layout /> : <LoginPage />
}

export default function App() {
  return (
    <QueryClientProvider client={queryClient}>
      <AuthProvider>
        <Gate />
        <Toaster />
      </AuthProvider>
    </QueryClientProvider>
  )
}
