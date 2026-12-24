import { Component, type ErrorInfo, type ReactNode } from 'react'
import { reportError } from '../errorReport'

/** When rendering throws: a short message instead of a blank page, and an error report. */
export class ErrorBoundary extends Component<{ children: ReactNode }, { failed: boolean }> {
  state = { failed: false }

  static getDerivedStateFromError() {
    return { failed: true }
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    reportError('render', error, { component: info.componentStack || undefined })
  }

  render() {
    if (!this.state.failed) return this.props.children
    return (
      <main className="wrap">
        <div className="error" role="alert">
          Something went wrong showing this page. <a href={window.location.pathname}>Reload it</a>, or go to
          the <a href="/">home page</a>.
        </div>
      </main>
    )
  }
}
