import { createContext, useContext, useEffect, useState, type ReactNode } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { api, getToken, setToken, type User } from './api'

interface AuthState {
  user: User | null
  loading: boolean
  login: (username: string, secret: string, mode: 'password' | 'token') => Promise<void>
  logout: () => void
}

const AuthContext = createContext<AuthState | null>(null)

export function AuthProvider({ children }: { children: ReactNode }) {
  const queryClient = useQueryClient()
  const [user, setUser] = useState<User | null>(null)
  const [loading, setLoading] = useState(true)

  useEffect(() => {
    const stored = localStorage.getItem('pdm_user')
    const token = getToken()
    if (!token) {
      setLoading(false)
      return
    }
    // Validate token by hitting vaults endpoint.
    api
      .listVaults()
      .then(() => {
        if (stored) {
          try {
            setUser(JSON.parse(stored) as User)
          } catch {
            setUser(null)
          }
        } else {
          setUser(null)
        }
      })
      .catch(() => {
        setToken(null)
        localStorage.removeItem('pdm_user')
        setUser(null)
      })
      .finally(() => setLoading(false))
  }, [])

  const login = async (username: string, secret: string, mode: 'password' | 'token') => {
    const body = mode === 'password' ? { username, password: secret } : { username, token: secret }
    const res = await api.login(body)
    const token = res.token ?? (mode === 'token' ? secret : null)
    if (!token) throw new Error('Login succeeded but no token was returned')
    queryClient.clear()
    setToken(token)
    const u: User = { id: res.user_id, username: res.username, role: res.role }
    localStorage.setItem('pdm_user', JSON.stringify(u))
    setUser(u)
  }

  const logout = () => {
    queryClient.clear()
    setToken(null)
    localStorage.removeItem('pdm_user')
    setUser(null)
  }

  return <AuthContext.Provider value={{ user, loading, login, logout }}>{children}</AuthContext.Provider>
}

export function useAuth(): AuthState {
  const ctx = useContext(AuthContext)
  if (!ctx) throw new Error('useAuth must be used within AuthProvider')
  return ctx
}
