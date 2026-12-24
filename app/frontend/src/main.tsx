import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import { BrowserRouter } from 'react-router-dom'
import { App } from './App'
import { AuthProvider, createAuthClient } from './auth'
import { ErrorBoundary } from './components/ErrorBoundary'
import { loadConfig } from './config'
import { installErrorReporting, reportError } from './errorReport'
import { MeProvider } from './me'
import './styles.css'
import './report/report.css'

installErrorReporting()
const root = createRoot(document.getElementById('root')!)

loadConfig()
  .then((config) => {
    const client = createAuthClient(config)
    root.render(
      <StrictMode>
        <ErrorBoundary>
          <AuthProvider client={client}>
            <MeProvider>
              <BrowserRouter>
                <App />
              </BrowserRouter>
            </MeProvider>
          </AuthProvider>
        </ErrorBoundary>
      </StrictMode>,
    )
  })
  .catch((err: unknown) => {
    reportError('error', err)
    root.render(
      <div className="wrap">
        <div className="error">The app could not start: {String(err)}</div>
      </div>,
    )
  })
